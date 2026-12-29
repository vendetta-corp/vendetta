//! What this worker does alike for every remote worker it forwards to, a
//! sandbox's, another person's, or another of the owner's through the
//! coordinator: per-connection handles, wrapping what comes
//! back (keys wrapped, one that cannot be dropped, paths removed), bounded
//! call times, and merging their entries into this worker's listings.
//! Who may call what, and the boundary, stay with `sandboxes::route` and
//! `peers::route`.

use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use std::{collections::HashMap, hash::Hash, marker::PhantomData, time::Duration};
use vendetta_protocol::{reach::STATE_READS, rpc::coordinator::WORKER_UNCERTAIN};

/// A remote worker's agent or entry, as a handle names it.
pub trait Target: Clone + Eq + Hash {
    /// What starts each handle for this kind: `PREFIX-NAMESPACE-N`.
    const PREFIX: &'static str;
}

/// The most handles for remote agents and entries a connection keeps.
const MAX_HANDLES: usize = 8192;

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
}

/// Fields that hold keys in what a remote worker returns, wrapped on the way out.
const KEY_FIELDS: [&str; 5] = [
    "process_key",
    "conversation_key",
    "manager",
    "previous",
    "current",
];

/// The arguments that name a prompt or a secret request by the id its listing
/// gives, by method.
const PROMPT_ARGS: [(&str, &str); 7] = [
    ("cancel_prompt", "prompt"),
    ("edit_prompt", "prompt"),
    ("hear_prompt", "prompt"),
    ("interrupt_agent", "held"),
    ("prompts", "prompts"),
    ("queue_prompt", "prompt"),
    ("secret_decide", "request"),
];

/// Methods whose answer names prompts or secret requests ([`Wrapping::wrap_prompts`]).
pub fn answers_prompts(method: &str) -> bool {
    matches!(
        method,
        "send_message"
            | "send_image"
            | "cancel_prompt"
            | "edit_prompt"
            | "hear_prompt"
            | "queue_prompt"
            | "secret_requests"
            | "prompts"
    )
}

/// Fields that hold lists of them.
const KEY_LISTS: [&str; 4] = ["members", "agents", "managers", "early_keys"];

/// How one kind of remote worker's answers are made safe to hand on.
pub struct Wrapping {
    /// Wraps one of the remote's keys with its name; `None` for one that
    /// is not its own.
    pub key: fn(&str, &str) -> Option<String>,
    /// Names one of the remote's prompts or secret requests here, by the
    /// remote's name and its own id for it.
    pub prompt: fn(&str, &str) -> String,
    /// The remote and its own id, for one so named.
    pub prompt_of: fn(&str) -> Option<(&str, &str)>,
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
                        Value::Array(keys) if KEY_LISTS.contains(&field.as_str()) => {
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

    /// [`Self::wrap`] for what `method` answered: the prompts and requests it
    /// names are the remote's too.
    pub fn wrap_answer(&self, name: &str, method: &str, value: &mut Value) {
        self.wrap(name, value);
        self.wrap_prompts(name, method, value);
    }

    /// The prompts and requests `method`'s answer names, as the remote `name`'s;
    /// one that names its remote already keeps it.
    pub fn wrap_prompts(&self, name: &str, method: &str, value: &mut Value) {
        let wrapped = |id: &str| match (self.prompt_of)(id) {
            Some(_) => id.to_owned(),
            None => (self.prompt)(name, id),
        };
        let rename = |entry: &mut Value, field: &str| {
            if let Some(Value::String(id)) = entry.get_mut(field) {
                *id = wrapped(id);
            }
        };
        let named = |entry: &mut Value| rename(entry, "prompt");
        match method {
            "send_message" | "send_image" | "cancel_prompt" | "edit_prompt" | "hear_prompt"
            | "queue_prompt" => named(value),
            "secret_requests" => {
                let requests = value.get_mut("requests").and_then(Value::as_array_mut);
                for request in requests.into_iter().flatten() {
                    rename(request, "id");
                }
            }
            "prompts" => {
                let mut each = |field: &str, change: &dyn Fn(&mut Value)| {
                    let entries = value.get_mut(field).and_then(Value::as_array_mut);
                    entries.into_iter().flatten().for_each(change);
                };
                each("prompts", &named);
                each("unanswered", &|id| {
                    if let Value::String(id) = id {
                        *id = wrapped(id);
                    }
                });
            }
            _ => {}
        }
    }

    /// The prompts and requests of the remote `name` that `method`'s `args`
    /// name, by its own ids again.
    pub fn unwrap_prompts(&self, name: &str, method: &str, args: &mut Value) {
        let own = |id: &mut String| {
            if let Some((_, inner)) = (self.prompt_of)(id).filter(|(remote, _)| *remote == name) {
                *id = inner.to_owned();
            }
        };
        let field = PROMPT_ARGS.iter().find(|(named, _)| *named == method);
        match field.and_then(|(_, field)| args.get_mut(*field)) {
            Some(Value::String(id)) => own(id),
            Some(Value::Array(ids)) => {
                for id in ids {
                    if let Value::String(id) = id {
                        own(id);
                    }
                }
            }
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
            read_time(method).map_or(self.short, |most| most.min(self.short))
        }
    }
}

/// What the coordinator gives a worker for another's call.
pub const FLEET: Bounds = Bounds {
    wait_max: 600,
    slow: &[
        "create_agent",
        "start_master",
        "resume_agent",
        "delete_agent",
        "close_agent",
        "kill_agent",
        "restart_agent",
        "close_idle_agent",
        "run_schedule",
        "trigger_schedule",
    ],
    long: Duration::from_secs(180),
    short: Duration::from_secs(60),
};

/// How long the worker a whole call (`fleet_call`) is for has to run it, its
/// channel's hello and finding the agent included. What a worker has itself,
/// as a sandbox's start, is bounded by `VENDETTA_TEST_FLEET_HOST_MS` in a test.
pub fn run_time(method: &str, args: &Value) -> Duration {
    use vendetta_protocol::reach::{Reach, reach};
    match method {
        // Asked by a router between its chats' messages, as what an agent does now is.
        "prompts" | "list_history" | "chat_people" | "person_notes" => Duration::from_secs(10),
        "service_call" => {
            let max = vendetta_protocol::services::MAX_DEADLINE;
            let slack = Duration::from_secs(15);
            match args["deadline_ms"].as_u64() {
                Some(ms) => Duration::from_millis(ms).min(max) + slack,
                None => max,
            }
        }
        _ if reach(method) == Some(Reach::At) && read_time(method).is_none() => {
            vendetta_protocol::deadline("FLEET_HOST", FLEET.long)
        }
        _ => FLEET.timeout(method, args),
    }
}

/// How long the worker that sends one waits: past [`run_time`], to hear why the
/// other gave up.
pub fn wait_time(method: &str, args: &Value) -> Duration {
    run_time(method, args) + Duration::from_secs(5)
}

/// The longest a read takes, over every place on its way, where that is less
/// than any other call. A chat router asks what each agent does on the one
/// thread all its chats share, so a place that hangs is given up soon; a
/// transcript or a file may take its time to arrive.
fn read_time(method: &str) -> Option<Duration> {
    match method {
        // Opened by the owner, whose apps wait 20 s. `VENDETTA_TEST_FLEET_PAGE_MS` in a test.
        "page_state" | "read_agent_page" | "read_page" | "save_page_state" => {
            Some(vendetta_protocol::deadline("FLEET_PAGE", PAGE))
        }
        _ => STATE_READS.contains(&method).then_some(STATE),
    }
}

/// How long another place has to say what an agent does now.
pub const STATE: Duration = Duration::from_secs(12);
/// How long another place has to hand over a page.
pub const PAGE: Duration = Duration::from_secs(10);

pub fn text<'a>(value: &'a Value, field: &str) -> &'a str {
    value[field].as_str().unwrap_or_default()
}

/// Every key `args` names in `fields`, as a string or a list of them.
pub fn keys_in<'a>(args: &'a Value, fields: &[&str]) -> Vec<&'a str> {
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
/// newest journals of a whole listing hold. An agent missing from the list of a
/// worker that just started may be found yet: it is asked again.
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
    let found = (listing[list].as_array().into_iter().flatten())
        .find(|entry| text(entry, field) == key)
        .and_then(|entry| entry["id"].as_str().map(str::to_owned));
    anyhow::ensure!(
        found.is_some() || listing["partial"] != true,
        "{}: {}",
        vendetta_protocol::WORKER_STARTING,
        vendetta_agents::agents::owner::Refusal::Starting
    );
    found.context(if history {
        "History entry no longer exists"
    } else {
        "Agent closed or restarted; refresh list_agents"
    })
}

/// Whether `method` takes a history entry's handle, which names a recorded conversation, for a
/// sandbox's and a person's alike.
pub(crate) fn takes_history(method: &str) -> bool {
    matches!(
        method,
        "resume_agent"
            | "agent_info"
            | "agent_commands"
            | "rename_agent"
            // What a chat reads of its agent, running or exited.
            | "read_agent_history"
            | "read_agent_messages"
            | "read_agent_page"
            | "read_agent_file_image"
    )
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

/// What a call about a list of agents did on each side that runs some of them:
/// one answer when all did it, else an error that says what each did.
#[derive(Default)]
pub struct Sides {
    merged: Option<Value>,
    unknown: Vec<String>,
    refused: Vec<String>,
    changed: Vec<String>,
}

impl Sides {
    /// Adds what `on` answered for its part, whose agents are in `list`. An answer
    /// without that list, which another's may be, says nothing of them was done.
    pub fn add(&mut self, on: &str, list: &str, answer: Result<Value>) {
        let answer = answer.and_then(|answer| {
            ensure!(answer[list].is_array(), "its answer names no {list}");
            Ok(answer)
        });
        match answer {
            Ok(mut answer) => {
                self.changed.push(format!("Changed on {on}"));
                match &mut self.merged {
                    Some(merged) => {
                        let more = answer[list].as_array_mut().map(std::mem::take);
                        extend(merged, list, more.unwrap_or_default());
                    }
                    None => self.merged = Some(answer),
                }
            }
            Err(error) if may_have_run(&error) => {
                let why = format!("{error:#}");
                let why = why.strip_prefix(WORKER_UNCERTAIN).unwrap_or(&why);
                let why = why.trim_start_matches(": ");
                self.unknown.push(format!("Unknown on {on}: {why}"));
            }
            Err(error) => self.refused.push(format!("Refused on {on}: {error:#}")),
        }
    }

    /// The one answer, or what each side did: what is unknown first, as it is
    /// what the caller has to look at.
    pub fn answer(self) -> Result<Option<Value>> {
        let lead = match (self.unknown.is_empty(), self.refused.is_empty()) {
            (true, true) => return Ok(self.merged),
            (true, false) => String::new(),
            (false, _) => format!("{WORKER_UNCERTAIN}: "),
        };
        let sides = [self.unknown, self.refused, self.changed].concat();
        bail!("{lead}{}", sides.join(". "))
    }
}

/// Whether a call that failed with `error` may have run all the same: a link on
/// its way ended, or no answer came in time.
fn may_have_run(error: &anyhow::Error) -> bool {
    vendetta_protocol_rt::uncertain(error) || error.to_string().starts_with(WORKER_UNCERTAIN)
}

/// Adds `recorded`, conversations a remote still records, to a history
/// listing's, which has the list only when it holds one.
pub fn add_recorded(listing: &mut Value, recorded: Value) {
    add_named(listing, "recorded", recorded);
}

/// [`add_recorded`], of any `field` of a history listing that names conversations.
pub fn add_named(listing: &mut Value, field: &str, named: Value) {
    let Value::Array(named) = named else {
        return;
    };
    if named.is_empty() {
        return;
    }
    match listing[field].as_array_mut() {
        Some(all) => all.extend(named),
        None => listing[field] = json!(named),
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

    #[test]
    fn a_whole_call_has_the_time_its_method_takes() {
        let time = |method| run_time(method, &Value::Null);
        for page in ["page_state", "read_page", "save_page_state"] {
            assert_eq!(time(page), PAGE, "{page}");
        }
        assert_eq!(time("prompts"), Duration::from_secs(10));
        for slow in ["sandbox_stop", "run_schedule", "create_agent"] {
            assert_eq!(time(slow), FLEET.long, "{slow}");
        }
        assert!(wait_time("jobs", &Value::Null) > time("jobs"));
    }

    #[derive(Clone, Debug, PartialEq, Eq, Hash)]
    struct Key(&'static str, bool);

    impl Target for Key {
        const PREFIX: &'static str = "test";
    }

    /// An answer another gives may have any shape: one that does not name the
    /// agents it was asked about is that side's refusal, first or last to come.
    #[test]
    fn a_side_whose_answer_names_no_agents_did_not_change_them() {
        let odd = [
            json!("agents"),
            json!(7),
            json!(null),
            json!(["agents"]),
            json!({}),
            json!({"agents": "one"}),
        ];
        for odd in odd {
            for first in [true, false] {
                let mut sides = Sides::default();
                let mut answers = vec![
                    ("this host", json!({"agents": ["own"], "kept": true})),
                    ("box", odd.clone()),
                ];
                if first {
                    answers.reverse();
                }
                for (on, answer) in answers {
                    sides.add(on, "agents", Ok(answer));
                }
                assert_eq!(
                    sides.answer().unwrap_err().to_string(),
                    "Refused on box: its answer names no agents. Changed on this host",
                    "{odd}"
                );
            }
        }
        let mut sides = Sides::default();
        for (on, agent) in [("this host", "own"), ("box", "its")] {
            sides.add(on, "agents", Ok(json!({"agents": [agent], "kept": true})));
        }
        let both = json!({"agents": ["own", "its"], "kept": true});
        assert_eq!(sides.answer().unwrap(), Some(both));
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
            bounds.timeout("send_message", &json!({})),
            Duration::from_secs(70)
        );
        // A transcript with its images may be slow to arrive; what an agent does now is not.
        assert_eq!(
            bounds.timeout("read_agent_messages", &json!({})),
            Duration::from_secs(70)
        );
        for method in ["page_state", "read_page", "save_page_state"] {
            assert_eq!(bounds.timeout(method, &json!({})), PAGE, "{method}");
        }
        assert_eq!(bounds.timeout("read_agent", &json!({})), STATE);
    }

    /// A prompt goes by the remote's name wherever an answer names it, and
    /// back to the remote by the remote's own id; another remote's stays as it is.
    #[test]
    fn a_remotes_prompts_are_named_as_its_own() {
        let wrapping = Wrapping {
            key: |_, _| None,
            prompt: vendetta_protocol::sandbox_prompt,
            prompt_of: vendetta_protocol::prompt_sandbox,
            marker: "sandbox",
            removed: &[],
            emptied: &[],
        };
        let answered = |method: &str, mut value: Value| {
            wrapping.wrap_answer("shop", method, &mut value);
            value
        };
        for method in ["send_message", "send_image", "cancel_prompt"] {
            assert_eq!(
                answered(method, json!({"prompt": "5f-1"})),
                json!({"prompt": "shop:5f-1"}),
                "{method}"
            );
        }
        // Not followed: it has no prompt to name.
        assert_eq!(
            answered("send_message", json!({"id": "a"})),
            json!({"id": "a"})
        );
        assert_eq!(
            answered(
                "prompts",
                json!({"prompts": [{"prompt": "5f-1"}], "unanswered": ["5f-2"]})
            ),
            json!({"prompts": [{"prompt": "shop:5f-1"}], "unanswered": ["shop:5f-2"]})
        );
        assert_eq!(
            answered("secret_requests", json!({"requests": [{"id": "9c"}]})),
            json!({"requests": [{"id": "shop:9c"}]})
        );
        // A question's text is not a prompt's id.
        assert_eq!(
            answered("read_agent", json!({"prompt": "Which one?"})),
            json!({"prompt": "Which one?"})
        );

        let asked = |method: &str, mut args: Value| {
            wrapping.unwrap_prompts("shop", method, &mut args);
            args
        };
        assert_eq!(
            asked("cancel_prompt", json!({"prompt": "shop:5f-1"})),
            json!({"prompt": "5f-1"})
        );
        assert_eq!(
            asked("interrupt_agent", json!({"id": "a", "held": "shop:5f-1"})),
            json!({"id": "a", "held": "5f-1"})
        );
        assert_eq!(
            asked(
                "prompts",
                json!({"prompts": ["shop:5f-1", "other:5f-1", "5f-1"]})
            ),
            json!({"prompts": ["5f-1", "other:5f-1", "5f-1"]})
        );
        assert_eq!(
            asked(
                "secret_decide",
                json!({"request": "shop:9c", "allow": true})
            ),
            json!({"request": "9c", "allow": true})
        );
        assert_eq!(
            asked("create_agent", json!({"prompt": "shop:5f-1"})),
            json!({"prompt": "shop:5f-1"})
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
