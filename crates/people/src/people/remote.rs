//! What this worker does alike for every remote worker it forwards to, a
//! sandbox's, another person's, or another of the owner's through the
//! coordinator: per-connection handles, wrapping what comes
//! back (keys wrapped, one that cannot be dropped, paths removed), bounded
//! call times, and merging their entries into this worker's listings.
//! Who may call what, and the boundary, stay with `sandboxes::route` and
//! `peers::route`.

use serde_json::{Value, json};
use std::{collections::HashMap, hash::Hash, marker::PhantomData, time::Duration};

/// A remote worker's agent or entry, as a handle names it.
pub trait Target: Clone + Eq + Hash {
    /// What starts each handle for this kind: `PREFIX-NAMESPACE-N`.
    const PREFIX: &'static str;
}

/// The most handles for remote agents and entries a connection keeps.
pub const MAX_HANDLES: usize = 8192;

/// Each connection's handles for remote agents, alongside its own.
pub struct Handles<T> {
    by_id: HashMap<String, T>,
    by_target: HashMap<T, String>,
    next: u64,
    kind: PhantomData<T>,
}

impl<T> Default for Handles<T> {
    fn default() -> Self {
        Self {
            by_id: HashMap::new(),
            by_target: HashMap::new(),
            next: 0,
            kind: PhantomData,
        }
    }
}

impl<T: Target> Handles<T> {
    pub fn handle(&mut self, namespace: &str, target: T) -> String {
        if let Some(id) = self.by_target.get(&target) {
            return id.clone();
        }
        // A remote worker chooses its keys; a connection keeps a bounded
        // number of handles for them. Listing again names them afresh.
        if self.by_id.len() >= MAX_HANDLES {
            self.by_id.clear();
            self.by_target.clear();
        }
        self.next += 1;
        let id = format!("{}-{namespace}-{}", T::PREFIX, self.next);
        self.by_id.insert(id.clone(), target.clone());
        self.by_target.insert(target, id.clone());
        id
    }

    pub fn get(&self, id: &str) -> Option<&T> {
        self.by_id.get(id)
    }

    /// The handle this connection already has for `target`.
    pub fn of(&self, target: &T) -> Option<&String> {
        self.by_target.get(target)
    }

    /// `id`, another connection's handle for `target`, names it here too.
    pub fn adopt(&mut self, id: &str, target: T) {
        self.by_id.insert(id.to_owned(), target);
    }
}

/// Fields that hold keys in what a remote worker returns, wrapped on the way out.
const KEY_FIELDS: [&str; 5] = [
    "process_key",
    "conversation_key",
    "manager",
    "previous",
    "current",
];

/// How one kind of remote worker's answers are made safe to hand on.
pub struct Wrapping {
    /// Wraps one of the remote's keys with its name; `None` for one that
    /// is not its own.
    pub key: fn(&str, &str) -> Option<String>,
    /// The field marking a final reference as the remote's.
    pub marker: &'static str,
    /// Fields removed wherever they appear.
    pub removed: &'static [&'static str],
    /// Fields emptied wherever they appear.
    pub emptied: &'static [&'static str],
}

impl Wrapping {
    /// Every key wrapped with `name` (one that cannot be is dropped), the
    /// remote's paths removed or emptied, and final references marked.
    pub fn wrap(&self, name: &str, value: &mut Value) {
        match value {
            Value::Object(map) => {
                for field in self.removed {
                    map.remove(*field);
                }
                for field in self.emptied {
                    if map.contains_key(*field) {
                        map.insert((*field).into(), json!(""));
                    }
                }
                for (field, item) in map.iter_mut() {
                    match item {
                        Value::String(key) if KEY_FIELDS.contains(&field.as_str()) => {
                            *item = (self.key)(name, key).map_or(Value::Null, Value::String);
                        }
                        Value::Array(keys)
                            if field == "members" || field == "agents" || field == "managers" =>
                        {
                            keys.retain_mut(|key| match key {
                                Value::String(text) => match (self.key)(name, text) {
                                    Some(wrapped) => {
                                        *text = wrapped;
                                        true
                                    }
                                    None => false,
                                },
                                other => {
                                    self.wrap(name, other);
                                    true
                                }
                            });
                        }
                        other => self.wrap(name, other),
                    }
                }
                if map.contains_key("record_id")
                    && map.contains_key("digest")
                    && map.contains_key("inode")
                {
                    map.insert(self.marker.into(), json!(name));
                }
            }
            Value::Array(items) => items.iter_mut().for_each(|item| self.wrap(name, item)),
            _ => {}
        }
    }

    /// For a `read_final` whose reference this kind marked: the remote's name
    /// and the arguments with the marker removed, as the remote wrote them.
    pub fn final_reference(&self, args: &Value) -> Option<(String, Value)> {
        let name = args["reference"][self.marker].as_str()?.to_owned();
        let mut args = args.clone();
        if let Some(reference) = args["reference"].as_object_mut() {
            reference.remove(self.marker);
        }
        Some((name, args))
    }
}

/// How long a forwarded method may take: waits and launches long, the rest short.
pub struct Bounds {
    /// The most a `wait_for_agent` may ask to wait, in seconds.
    pub wait_max: u64,
    /// Methods that take `long`.
    pub slow: &'static [&'static str],
    pub long: Duration,
    pub short: Duration,
}

impl Bounds {
    pub fn timeout(&self, method: &str, args: &Value) -> Duration {
        if method == "wait_for_agent" {
            let asked = args["timeout_seconds"]
                .as_u64()
                .unwrap_or(10)
                .clamp(1, self.wait_max);
            return Duration::from_secs(asked + 30);
        }
        if self.slow.contains(&method) {
            self.long
        } else {
            self.short
        }
    }
}

pub fn text<'a>(value: &'a Value, field: &str) -> &'a str {
    value[field].as_str().unwrap_or_default()
}

/// Every key `args` names in `fields`, as a string or a list of them.
pub(super) fn keys_in<'a>(args: &'a Value, fields: &[&str]) -> Vec<&'a str> {
    let mut keys = Vec::new();
    for field in fields {
        match &args[*field] {
            Value::String(key) => keys.push(key.as_str()),
            Value::Array(items) => keys.extend(items.iter().filter_map(Value::as_str)),
            _ => {}
        }
    }
    keys
}

/// The remote's own handle for its agent `key` (a process key) or, with
/// `history`, its entry (a conversation key), as `call` lists them on the
/// connection the next call goes on: handles are per connection. Only a
/// listing is made, so a failure sent nothing the caller asked for. An entry
/// is asked for by its key, so one of any age is found, not only those the
/// newest journals of a whole listing hold.
pub fn inner_handle(
    mut call: impl FnMut(&str, Value) -> anyhow::Result<Value>,
    key: &str,
    history: bool,
) -> anyhow::Result<String> {
    use anyhow::Context;
    let (method, list, field, params) = if history {
        (
            "list_history",
            "entries",
            "conversation_key",
            json!({"conversation_key": key}),
        )
    } else {
        ("list_agents", "agents", "process_key", json!({}))
    };
    let listing = call(method, params).map_err(|error| anyhow::anyhow!("{error:#}"))?;
    listing[list]
        .as_array()
        .into_iter()
        .flatten()
        .find(|entry| text(entry, field) == key)
        .and_then(|entry| entry["id"].as_str().map(str::to_owned))
        .context(if history {
            "History entry no longer exists"
        } else {
            "Agent closed or restarted; refresh list_agents"
        })
}

/// `method` on a remote worker's agent or entry `key`: `args` with that
/// worker's own handle for it on this channel, which `call` asks. Under a
/// request ID it is asked even when nothing there has the key now: that very
/// command, asked before, may have ended it, which only that worker knows.
pub fn call_inner(
    mut call: impl FnMut(&str, Value, Duration) -> anyhow::Result<Value>,
    key: &str,
    history: bool,
    method: &str,
    mut args: Value,
    timeout: Duration,
) -> anyhow::Result<Value> {
    let found = inner_handle(
        |method, params| call(method, params, Duration::from_secs(30)),
        key,
        history,
    );
    let gone = match found {
        Ok(id) => {
            args["id"] = json!(id);
            None
        }
        Err(gone) if args.get("request_id").is_some() => {
            args["id"] = json!("");
            Some(gone)
        }
        Err(gone) => return Err(gone),
    };
    call(method, args, timeout).map_err(|error| match gone {
        Some(gone) if !vendetta_protocol::uncertain(&error) => gone,
        _ => error,
    })
}

/// Where a command under a `request_id` was passed on to run: that worker
/// keeps its result, so asking again asks it. Names only.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PassedOn {
    /// The agent's or entry's key, wrapped with who runs it; for a launch, the
    /// place it went to (`worker:…`, `sandbox:NAME`, `peer:…`).
    pub to: String,
    /// `to` is a history entry's conversation key.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub history: bool,
    /// A launch's folder made for it, which asking again uses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
}

impl PassedOn {
    pub fn to(to: impl Into<String>, history: bool) -> Self {
        Self {
            to: to.into(),
            history,
            cwd: None,
        }
    }
}

/// A forwarded answer's handle, the caller's again in place of the remote's.
pub fn restore_id(result: &mut Value, host_id: Value) {
    if result.get("id").is_some() {
        result["id"] = host_id;
    }
}

/// Adds remote entries after this worker's own in `listing[list]`.
pub fn extend(listing: &mut Value, list: &str, added: Vec<Value>) {
    if let Some(entries) = listing[list].as_array_mut() {
        entries.extend(added);
    }
}

/// Adds `recorded`, conversations a remote still records, to a history
/// listing's, which has the list only when it holds one.
pub fn add_recorded(listing: &mut Value, recorded: Value) {
    let Value::Array(recorded) = recorded else {
        return;
    };
    if recorded.is_empty() {
        return;
    }
    match listing["recorded"].as_array_mut() {
        Some(all) => all.extend(recorded),
        None => listing["recorded"] = json!(recorded),
    }
}

/// Adds the conversations `answer` still records to `recorded`, a list.
pub fn take_recorded(recorded: &mut Value, answer: &Value) {
    if let (Some(all), Some(more)) = (recorded.as_array_mut(), answer["recorded"].as_array()) {
        all.extend(more.iter().cloned());
    }
}

/// Sorts a history listing's `entries` newest first by `updated_ms`, the
/// last activity each row shows, whatever their state or where they run;
/// ties keep their order.
pub fn sort_history(listing: &mut Value) {
    if let Some(entries) = listing["entries"].as_array_mut() {
        entries.sort_by_key(|entry| {
            std::cmp::Reverse(entry["updated_ms"].as_i64().unwrap_or_default())
        });
    }
}

/// The overview's sections of entries.
pub const SECTIONS: [&str; 4] = ["attention", "running", "ready", "ended"];

/// Sorts a merged overview as the worker sorts its own: attention oldest
/// first, the rest newest first.
pub fn sort_overview(board: &mut Value) {
    let by = |entry: &Value| entry["updated_ms"].as_i64().unwrap_or_default();
    if let Some(list) = board["attention"].as_array_mut() {
        list.sort_by_key(by);
    }
    for section in ["running", "ready", "ended"] {
        if let Some(list) = board[section].as_array_mut() {
            list.sort_by_key(|entry| std::cmp::Reverse(by(entry)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Debug, PartialEq, Eq, Hash)]
    struct Key(&'static str, bool);

    impl Target for Key {
        const PREFIX: &'static str = "test";
    }

    #[test]
    fn handles_are_stable_per_target() {
        let mut handles = Handles::default();
        let id = handles.handle("ns", Key("k", false));
        assert!(id.starts_with("test-ns-"));
        assert_eq!(handles.handle("ns", Key("k", false)), id);
        assert_ne!(handles.handle("ns", Key("k", true)), id);
        assert_eq!(handles.get(&id), Some(&Key("k", false)));
    }

    #[test]
    fn waits_are_bounded() {
        let bounds = Bounds {
            wait_max: 30,
            slow: &["create_agent"],
            long: Duration::from_secs(200),
            short: Duration::from_secs(70),
        };
        let wait =
            |seconds: u64| bounds.timeout("wait_for_agent", &json!({"timeout_seconds": seconds}));
        assert_eq!(wait(600), Duration::from_secs(60));
        assert_eq!(wait(0), Duration::from_secs(31));
        assert_eq!(
            bounds.timeout("create_agent", &json!({})),
            Duration::from_secs(200)
        );
        assert_eq!(
            bounds.timeout("read_agent", &json!({})),
            Duration::from_secs(70)
        );
    }

    #[test]
    fn keys_are_found_in_strings_and_lists() {
        let args = json!({"manager": "a", "members": ["b", 1, "c"], "other": "d"});
        assert_eq!(keys_in(&args, &["manager", "members"]), ["a", "b", "c"]);
    }

    /// The History tab's rows, newest first by the time each shows: a
    /// running agent active hours ago goes below an idle one active now,
    /// and another worker's or sandbox's entries take their place by time.
    #[test]
    fn history_lists_newest_first_whatever_the_state() {
        let row = |title: &str, state: &str, exited: bool, muted: bool, updated_ms: i64| json!({"title": title, "state": state, "exited": exited, "muted": muted, "updated_ms": updated_ms});
        let mut listing = json!({"entries": [
            row("Tesla ads", "running", false, false, 1_000),
            row("HELIX", "running", false, false, 9_000),
            row("Add support", "running", false, false, 500),
            row("Agy", "idle", false, false, 8_000),
            row("Checking photos", "input", false, false, 6_000),
            row("Old", "stopped", true, false, 700),
            row("Recent exit", "stopped", true, false, 7_000),
            row("Muted", "running", false, true, 7_500),
        ]});
        // A sandbox's entry, added after this worker's own.
        extend(
            &mut listing,
            "entries",
            vec![row("CEO", "idle", false, false, 8_500)],
        );
        sort_history(&mut listing);
        let titles: Vec<&str> = listing["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["title"].as_str().unwrap())
            .collect();
        assert_eq!(
            titles,
            [
                "HELIX",
                "CEO",
                "Agy",
                "Muted",
                "Recent exit",
                "Checking photos",
                "Tesla ads",
                "Old",
                "Add support"
            ]
        );
    }
}
