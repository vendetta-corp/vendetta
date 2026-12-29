//! The process keys agents were listed by before their harness named a
//! session, and the conversation each became: what a link made that early
//! opens (`list_agents` and `list_history` give it as `early_keys`). Kept in
//! the state directory across restarts, past the agent's exit; keys only.
//!
//! A process key names its process's first conversation and no other. Once
//! nothing can tell which of two conversations a link by it was made for, it
//! names none.
use crate::agents::kept::Store;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::Mutex,
    time::{Duration, Instant},
};

/// The most process keys kept; past it, the oldest of exited agents go first.
const LIMIT: usize = 4096;
/// The most of one conversation's an entry lists, its newest.
const LISTED: usize = 32;
/// How long an exited agent's last records may take to reach the history.
const SETTLE: Duration = Duration::from_secs(10);

/// What a process key listed without a session became.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Became {
    /// No session yet.
    Unnamed,
    /// This conversation, its first.
    Named(String),
    /// That one, but it is listed without a session again: the next may be another.
    Again(String),
    /// More than one conversation was, or may have been, listed by it.
    Several,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Early {
    pub became: Became,
    /// When it was first listed, Unix milliseconds.
    pub at_ms: i64,
}

/// By process key.
pub type EarlyKeys = BTreeMap<String, Early>;

/// What `known` becomes as its live process is listed in conversation `now`
/// (`None`: without a session); `None` when nothing changes. `ran` gives the
/// conversations its process is recorded in.
fn listed(
    known: Option<&Became>,
    now: Option<&str>,
    ran: impl FnOnce() -> BTreeSet<String>,
) -> Option<Became> {
    match (known, now) {
        (None, None) => Some(Became::Unnamed),
        // It may have left another one no listing saw, as while the worker was down.
        (Some(Became::Unnamed), Some(now)) => Some(if ran().iter().all(|key| key == now) {
            Became::Named(now.to_owned())
        } else {
            Became::Several
        }),
        (Some(Became::Named(first)), None) => Some(Became::Again(first.clone())),
        (Some(Became::Again(first)), Some(now)) => Some(if first == now {
            Became::Named(first.clone())
        } else {
            Became::Several
        }),
        _ => None,
    }
}

/// What `known` is once its process ended, by the conversations it `ran`:
/// `None` when it had none.
fn ended(known: &Became, ran: &BTreeSet<String>) -> Option<Became> {
    let mut keys = ran.iter();
    match (known, keys.next(), keys.next()) {
        (Became::Unnamed, None, _) => None,
        (Became::Unnamed, Some(only), None) => Some(Became::Named(only.clone())),
        (Became::Again(first), only, None) if only.is_none_or(|only| only == first) => {
            Some(Became::Named(first.clone()))
        }
        (Became::Unnamed | Became::Again(_), ..) => Some(Became::Several),
        (settled, ..) => Some(settled.clone()),
    }
}

/// Trims past [`LIMIT`]: exited agents' oldest first, then the oldest.
fn trim(keys: &mut EarlyKeys, exited: impl Fn(&str) -> bool) {
    let over = keys.len().saturating_sub(LIMIT);
    if over == 0 {
        return;
    }
    let mut oldest: Vec<(i64, String)> = keys
        .iter()
        .map(|(key, early)| (early.at_ms, key.clone()))
        .collect();
    oldest.sort();
    let mut going: Vec<&String> = oldest
        .iter()
        .map(|(_, key)| key)
        .filter(|key| exited(key))
        .take(over)
        .collect();
    let live = over - going.len();
    if live > 0 {
        let gone: BTreeSet<&String> = going.iter().copied().collect();
        let rest = oldest.iter().map(|(_, key)| key);
        going.extend(rest.filter(|key| !gone.contains(key)).take(live));
    }
    for key in going {
        keys.remove(key);
    }
}

vendetta_instance::instance_local! {
    static EARLY: Store<EarlyKeys> = Store::new("early-keys.json", "early-keys.lock", "early agent keys");
}
vendetta_instance::instance_local! {
    /// When an unsettled key's process was first seen exited.
    static EXITED: Mutex<Option<HashMap<String, Instant>>> = Mutex::new(None);
}

fn exited(process: &str) -> bool {
    vendetta_protocol::process_identity(process).is_none_or(|(boot, _, pid, start)| {
        boot != vendetta_ui_common::process::boot_id()
            || crate::agents::history::process_exited(pid, start)
    })
}

/// The conversations `process` is recorded in, by its status records and the history.
fn ran(process: &str) -> BTreeSet<String> {
    let Some((boot, provider, pid, start)) = vendetta_protocol::process_identity(process) else {
        return BTreeSet::new();
    };
    let mut sessions = crate::agents::history::sessions_of(boot, provider, pid, start);
    if boot == vendetta_ui_common::process::boot_id() {
        sessions.extend(crate::agents::hooks::sessions_of(provider, pid, start));
    }
    sessions
        .iter()
        .map(|session| vendetta_protocol::conversation_key(boot, provider, pid, start, session))
        .collect()
}

/// The chat the ended `process` names: its first conversation, as it was
/// followed, else the only one it is recorded in. None once it may be another's.
pub fn conversation_of(process: &str) -> Option<String> {
    match EARLY.current().get(process).map(|early| &early.became) {
        Some(Became::Named(conversation)) => return Some(conversation.clone()),
        Some(Became::Again(_) | Became::Several) => return None,
        Some(Became::Unnamed) | None => {}
    }
    let mut ran = ran(process).into_iter();
    let only = ran.next().filter(|_| ran.next().is_none())?;
    // Checked last: its journal may have dropped the first one's records.
    (!crate::agents::history::journal_full(process)).then_some(only)
}

/// Follows this worker's live agents, each `(process key, conversation key)`,
/// the same while it has no session; and settles the keys of those that exited.
/// Saved before the listing answers: its keys are what links are made of.
pub fn follow(agents: &[(&str, &str)]) {
    let known = EARLY.current();
    let news = agents.iter().any(|(process, conversation)| {
        let now = (process != conversation).then_some(*conversation);
        let became = known.get(*process).map(|early| &early.became);
        listed(became, now, BTreeSet::new).is_some()
    });
    let settling = settling(&known);
    if !news && settling.is_empty() {
        return;
    }
    let now_ms = chrono::Utc::now().timestamp_millis();
    let saved = EARLY.update(|keys| {
        for (process, conversation) in agents {
            let now = (process != conversation).then_some(*conversation);
            let known = keys.get(*process);
            let became = listed(known.map(|early| &early.became), now, || ran(process));
            if let Some(became) = became {
                let at_ms = known.map_or(now_ms, |early| early.at_ms);
                keys.insert((*process).to_owned(), Early { became, at_ms });
            }
        }
        for process in &settling {
            let Some(early) = keys.get_mut(process) else {
                continue;
            };
            match ended(&early.became, &ran(process)) {
                Some(became) => early.became = became,
                None => {
                    keys.remove(process);
                }
            }
        }
        trim(keys, exited);
        Ok(())
    });
    if let Err(error) = saved {
        eprintln!("Early agent keys: {error:#}");
    }
}

/// The unsettled keys whose process exited, once its last records had
/// [`SETTLE`] to come: by one of them alone, a key could name the wrong conversation.
fn settling(known: &EarlyKeys) -> Vec<String> {
    let mut seen = EXITED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    due(
        seen.get_or_insert_with(HashMap::new),
        known,
        exited,
        vendetta_protocol::scaled(SETTLE),
    )
}

/// Those of `known` `exited` at least `settle` ago, by when each was first
/// `seen` to have.
fn due(
    seen: &mut HashMap<String, Instant>,
    known: &EarlyKeys,
    exited: impl Fn(&str) -> bool,
    settle: Duration,
) -> Vec<String> {
    let gone: BTreeSet<&String> = known
        .iter()
        .filter(|(_, early)| matches!(early.became, Became::Unnamed | Became::Again(_)))
        .map(|(process, _)| process)
        .filter(|process| exited(process))
        .collect();
    seen.retain(|process, _| gone.contains(process));
    gone.into_iter()
        .filter(|process| {
            let since = seen.entry((*process).clone()).or_insert_with(Instant::now);
            since.elapsed() >= settle
        })
        .cloned()
        .collect()
}

/// Each listed entry's `early_keys`, the process keys its conversation was
/// listed by before it had a session, and `process_key_spent` where its own
/// process key names another conversation, or none.
pub fn mark(entries: &mut [Value]) {
    let keys = EARLY.current();
    mark_with(&keys, entries);
}

fn mark_with(keys: &EarlyKeys, entries: &mut [Value]) {
    if keys.is_empty() {
        return;
    }
    let mut named: HashMap<&str, Vec<(i64, &str)>> = HashMap::new();
    for (process, early) in keys {
        if let Became::Named(conversation) = &early.became {
            let of = named.entry(conversation).or_default();
            of.push((early.at_ms, process));
        }
    }
    for of in named.values_mut() {
        of.sort_unstable();
        of.drain(..of.len().saturating_sub(LISTED));
    }
    for entry in entries {
        let conversation = entry["conversation_key"].as_str().unwrap_or_default();
        let process = entry["process_key"].as_str().unwrap_or_default();
        let spent = match keys.get(process).map(|early| &early.became) {
            Some(Became::Named(_)) => conversation == process,
            Some(Became::Again(_) | Became::Several) => true,
            Some(Became::Unnamed) | None => false,
        };
        let early: Vec<&str> = named
            .get(conversation)
            .into_iter()
            .flatten()
            .map(|(_, process)| *process)
            .collect();
        let early = (!early.is_empty()).then(|| json!(early));
        if let Some(early) = early {
            entry["early_keys"] = early;
        }
        if spent {
            entry["process_key_spent"] = json!(true);
        }
    }
}

/// Forgets deleted conversations `gone`. A process still running goes on in
/// another one, which its key never names.
pub fn forget(gone: &[String]) -> Result<()> {
    EARLY.update(|keys| {
        keys.retain(|process, early| match &early.became {
            Became::Named(key) | Became::Again(key) if gone.contains(key) => {
                early.became = Became::Several;
                !exited(process)
            }
            _ => !gone.contains(process) || !exited(process),
        });
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(keys: &[&str]) -> BTreeSet<String> {
        keys.iter().map(|key| (*key).to_owned()).collect()
    }

    /// What a process listed in each of `names` in turn became.
    fn after(names: &[Option<&str>]) -> Option<Became> {
        names.iter().fold(None, |known, now| {
            listed(known.as_ref(), *now, BTreeSet::new).or(known)
        })
    }

    fn named(key: &str) -> Option<Became> {
        Some(Became::Named(key.into()))
    }

    #[test]
    fn a_process_key_names_its_first_conversation_or_none() {
        assert_eq!(after(&[Some("a")]), None, "no link was made by its key");
        assert_eq!(after(&[None]), Some(Became::Unnamed));
        assert_eq!(after(&[None, Some("a")]), named("a"));
        // After `/clear`, a link made before stays the first one's.
        assert_eq!(after(&[None, Some("a"), Some("b")]), named("a"));
        // Not read for a moment, and back in the same one.
        assert_eq!(after(&[None, Some("a"), None, Some("a")]), named("a"));
        // Without a session in between, a link may be either's.
        let again = [None, Some("a"), None];
        assert_eq!(after(&again), Some(Became::Again("a".into())));
        let two = [None, Some("a"), None, Some("b")];
        assert_eq!(after(&two), Some(Became::Several));
        let back = [None, Some("a"), None, Some("b"), Some("a")];
        assert_eq!(after(&back), Some(Became::Several));
    }

    #[test]
    fn a_first_conversation_no_listing_saw_is_not_mistaken_for_the_next() {
        let unnamed = Some(&Became::Unnamed);
        let ran = |keys: &'static [&'static str]| move || set(keys);
        assert_eq!(listed(unnamed, Some("a"), ran(&["a"])), named("a"));
        let two = listed(unnamed, Some("b"), ran(&["a", "b"]));
        assert_eq!(two, Some(Became::Several));
    }

    #[test]
    fn an_exit_settles_by_what_was_recorded() {
        let again = Became::Again("a".into());
        assert_eq!(ended(&Became::Unnamed, &set(&[])), None);
        assert_eq!(ended(&Became::Unnamed, &set(&["a"])), named("a"));
        let two = ended(&Became::Unnamed, &set(&["a", "b"]));
        assert_eq!(two, Some(Became::Several));
        assert_eq!(ended(&again, &set(&[])), named("a"));
        assert_eq!(ended(&again, &set(&["a"])), named("a"));
        assert_eq!(ended(&again, &set(&["b"])), Some(Became::Several));
        assert_eq!(ended(&again, &set(&["a", "b"])), Some(Became::Several));
    }

    #[test]
    fn an_exited_agents_key_settles_only_once_its_last_records_had_time() {
        let early = |became| Early { became, at_ms: 1 };
        let keys = EarlyKeys::from([
            ("exited".into(), early(Became::Unnamed)),
            ("live".into(), early(Became::Unnamed)),
            ("settled".into(), early(Became::Named("a".into()))),
        ]);
        let mut seen = HashMap::new();
        let gone = |key: &str| key != "live";
        assert!(due(&mut seen, &keys, gone, SETTLE).is_empty());
        assert_eq!(due(&mut seen, &keys, gone, Duration::ZERO), ["exited"]);
        assert_eq!(seen.len(), 1);
        assert!(due(&mut seen, &keys, |_| false, Duration::ZERO).is_empty());
        assert!(seen.is_empty(), "no longer waited for");
    }

    #[test]
    fn the_limit_trims_the_oldest_exited_before_any_live() {
        let mut keys: EarlyKeys = (0..LIMIT + 2)
            .map(|index| {
                let early = Early {
                    became: Became::Unnamed,
                    at_ms: index as i64,
                };
                (format!("k{index}"), early)
            })
            .collect();
        trim(&mut keys, |key| key != "k0");
        assert_eq!(keys.len(), LIMIT);
        assert!(keys.contains_key("k0"), "live");
        assert!(!keys.contains_key("k1") && !keys.contains_key("k2"));
        // With none exited it stays bounded all the same.
        keys.insert("new".into(), keys["k0"].clone());
        trim(&mut keys, |_| false);
        assert_eq!(keys.len(), LIMIT);
    }

    #[test]
    fn entries_say_which_early_keys_name_them() {
        let early = |became| Early { became, at_ms: 1 };
        let keys = EarlyKeys::from([
            ("p1".into(), early(Became::Named("a".into()))),
            ("p2".into(), early(Became::Several)),
            ("p3".into(), early(Became::Again("c".into()))),
            ("p4".into(), early(Became::Unnamed)),
        ]);
        let entry = |conversation: &str, process: &str| {
            let mut entries = [json!({"conversation_key": conversation, "process_key": process})];
            mark_with(&keys, &mut entries);
            let spent = entries[0]["process_key_spent"] == true;
            (entries[0]["early_keys"].clone(), spent)
        };
        assert_eq!(entry("a", "p1"), (json!(["p1"]), false));
        assert_eq!(entry("a", "resumed"), (json!(["p1"]), false));
        assert_eq!(entry("after-clear", "p1"), (Value::Null, false));
        assert_eq!(entry("p1", "p1"), (Value::Null, true), "an older scan's");
        assert_eq!(entry("b", "p2"), (Value::Null, true));
        assert_eq!(entry("p3", "p3"), (Value::Null, true));
        assert_eq!(entry("c", "elsewhere"), (Value::Null, false));
        assert_eq!(entry("p4", "p4"), (Value::Null, false));
    }
}
