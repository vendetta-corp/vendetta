//! What carries over when an app switches endpoints, between a coordinator
//! and one of its workers (docs/app-protocol.md, "Workers"): each endpoint
//! gives the same chat its own `id`, so the open chat and the drafts move to
//! the new snapshot's chat with the same `fleet_key`. Both apps call [`carry`]
//! once the new endpoint's snapshot is in; its cases are
//! `fixtures/kit/carry.json`.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

/// A chat of a snapshot, as much of it as a switch needs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CarryTopic {
    pub id: String,
    #[serde(default)]
    pub fleet_key: Option<String>,
}

/// The open chat and the drafts, as the new endpoint names them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Carried {
    /// The chat to show: the open one's counterpart; none when it has none
    /// there, so the app shows the chat list instead of another chat.
    pub open: Option<String>,
    /// Each draft under its chat's new id. A draft of a chat with no
    /// counterpart stays under its id unless that id is another chat's there,
    /// where it would show in the wrong chat; keys that name no chat (the root
    /// chat's) are kept as they are.
    pub drafts: BTreeMap<String, String>,
}

/// Moves `open` and `drafts` from the chats of the old endpoint, `before`,
/// to those of the new one, `after`, by `fleet_key`.
pub fn carry(
    open: Option<&str>,
    drafts: &BTreeMap<String, String>,
    before: &[CarryTopic],
    after: &[CarryTopic],
) -> Carried {
    // Neither endpoint names any: an older server, whose ids are the same at both.
    if before
        .iter()
        .chain(after)
        .all(|topic| topic.fleet_key.is_none())
    {
        return Carried {
            open: open.map(str::to_owned),
            drafts: drafts.clone(),
        };
    }
    let by_key: HashMap<&str, &str> = after
        .iter()
        .filter_map(|topic| Some((topic.fleet_key.as_deref()?, topic.id.as_str())))
        .collect();
    let moved: HashMap<&str, Option<&str>> = before
        .iter()
        .map(|topic| {
            let to = topic
                .fleet_key
                .as_deref()
                .and_then(|key| by_key.get(key).copied());
            (topic.id.as_str(), to)
        })
        .collect();
    let taken: HashSet<&str> = after.iter().map(|topic| topic.id.as_str()).collect();
    let open = open.and_then(|id| match moved.get(id) {
        Some(to) => to.map(str::to_owned),
        // A chat the old endpoint did not list: nothing to tell it by.
        None => Some(id.to_owned()),
    });
    let mut carried = BTreeMap::new();
    // Moved drafts first: one that moves onto an id wins over one left there.
    let mut left = Vec::new();
    for (key, text) in drafts {
        match moved.get(key.as_str()) {
            Some(Some(to)) => {
                carried.insert((*to).to_owned(), text.clone());
            }
            Some(None) if taken.contains(key.as_str()) => {}
            _ => left.push((key.clone(), text.clone())),
        }
    }
    for (key, text) in left {
        carried.entry(key).or_insert(text);
    }
    Carried {
        open,
        drafts: carried,
    }
}

/// For the web client: [`carry`] with JSON in and out.
#[cfg(feature = "wasm")]
mod web {
    use wasm_bindgen::prelude::*;

    /// `open` (or null), `drafts` (`{id: text}`), and both snapshots' `topics`
    /// as JSON; `{open, drafts}` as JSON.
    #[wasm_bindgen(js_name = carryOver)]
    pub fn carry_over(open: Option<String>, drafts: &str, before: &str, after: &str) -> String {
        let drafts = serde_json::from_str(drafts).unwrap_or_default();
        let before: Vec<super::CarryTopic> = serde_json::from_str(before).unwrap_or_default();
        let after: Vec<super::CarryTopic> = serde_json::from_str(after).unwrap_or_default();
        serde_json::to_string(&super::carry(open.as_deref(), &drafts, &before, &after))
            .unwrap_or_default()
    }
}

/// For the iOS kit, through UniFFI.
#[cfg(feature = "ffi")]
mod ffi {
    use std::collections::{BTreeMap, HashMap};

    #[derive(uniffi::Record)]
    pub struct KitCarryTopic {
        pub id: String,
        pub fleet_key: Option<String>,
    }

    #[derive(uniffi::Record)]
    pub struct KitCarried {
        pub open: Option<String>,
        pub drafts: HashMap<String, String>,
    }

    fn topics(topics: Vec<KitCarryTopic>) -> Vec<super::CarryTopic> {
        topics
            .into_iter()
            .map(|topic| super::CarryTopic {
                id: topic.id,
                fleet_key: topic.fleet_key,
            })
            .collect()
    }

    /// The open chat and the drafts after a switch of endpoints.
    #[uniffi::export]
    pub fn kit_carry(
        open: Option<String>,
        drafts: HashMap<String, String>,
        before: Vec<KitCarryTopic>,
        after: Vec<KitCarryTopic>,
    ) -> KitCarried {
        let drafts: BTreeMap<String, String> = drafts.into_iter().collect();
        let carried = super::carry(open.as_deref(), &drafts, &topics(before), &topics(after));
        KitCarried {
            open: carried.open,
            drafts: carried.drafts.into_iter().collect(),
        }
    }
}
