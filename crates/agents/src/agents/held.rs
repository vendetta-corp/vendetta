//! What the worker holds for new agents still starting: a first message
//! (`create_agent --prompt`) or a new manager's brief, sent once the agent
//! takes input. The messages stay in memory; only which conversation had one
//! and of what kind is kept in `held.json`, so a worker that restarts first
//! notes on each that it was not sent.
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::{Mutex, atomic::AtomicU64, atomic::Ordering},
};

const FILE: &str = "held.json";
/// The most holds the file keeps.
const LIMIT: usize = 256;
const MAX_BYTES: u64 = 256 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Prompt,
    Brief,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Hold {
    /// The conversation's key, the process key until the provider names it.
    key: String,
    kind: Kind,
}

vendetta_instance::instance_local! {
    static HOLDS: Mutex<BTreeMap<u64, Hold>> = Mutex::new(BTreeMap::new());
}
vendetta_instance::instance_local! {
    static NEXT: AtomicU64 = AtomicU64::new(1);
}

fn save(holds: &BTreeMap<u64, Hold>) {
    if let Err(error) = save_in(&vendetta_protocol_rt::state_directory(), holds) {
        eprintln!("Held messages not recorded: {error:#}");
    }
}

fn save_in(dir: &Path, holds: &BTreeMap<u64, Hold>) -> anyhow::Result<()> {
    let listed: Vec<&Hold> = holds.values().take(LIMIT).collect();
    vendetta_protocol_rt::write_private(&dir.join(FILE), &serde_json::to_vec(&listed)?)
}

/// The holds recorded in `dir`.
fn recorded(dir: &Path) -> Vec<Hold> {
    vendetta_protocol_rt::load_state(
        dir,
        FILE,
        MAX_BYTES,
        "held.json is too large",
        "held.json is not valid",
    )
    .unwrap_or_else(|error| {
        eprintln!("Held messages a restart ended are not known: {error:#}");
        Vec::new()
    })
}

/// Records a hold for `key`; its id for [`rekey`] and [`end`].
pub fn begin(kind: Kind, key: &str) -> u64 {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let mut holds = HOLDS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    holds.insert(
        id,
        Hold {
            key: key.to_owned(),
            kind,
        },
    );
    save(&holds);
    id
}

/// The hold's conversation, once the provider names it.
pub fn rekey(id: u64, key: &str) {
    let mut holds = HOLDS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(hold) = holds.get_mut(&id)
        && hold.key != key
    {
        hold.key = key.to_owned();
        save(&holds);
    }
}

/// The hold's conversation as known now; none once it ended.
pub fn key(id: u64) -> Option<String> {
    let holds = HOLDS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    holds.get(&id).map(|hold| hold.key.clone())
}

/// The hold ended: sent, or noted as not sent.
pub fn end(id: u64) {
    let mut holds = HOLDS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if holds.remove(&id).is_some() {
        save(&holds);
    }
}

/// The note for a hold a restart ended.
fn lost(kind: Kind) -> &'static str {
    match kind {
        Kind::Prompt => {
            "Its first message was not sent: Vendetta restarted while it waited for the agent to take input. Send it again."
        }
        Kind::Brief => {
            "Its brief was not sent: Vendetta restarted while it waited for the manager to take input. Tell it what to do."
        }
    }
}

/// The holds the last worker left, recorded until they are noted.
#[must_use = "their chats hear of them through `note`"]
pub struct Left(Vec<u64>);

/// At the worker's start, before it can hold anything itself: takes over the
/// holds the last worker left.
pub fn left() -> Left {
    let left = recorded(&vendetta_protocol_rt::state_directory());
    let mut holds = HOLDS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let taken = left.into_iter().map(|hold| {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        holds.insert(id, hold);
        id
    });
    Left(taken.collect())
}

impl Left {
    /// Once the worker tells its clients of notes: notes each on its
    /// conversation, then forgets it.
    pub fn note(self) {
        for id in self.0 {
            let hold = HOLDS
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .get(&id)
                .cloned();
            if let Some(hold) = hold {
                crate::agents::annotations::worker_note(&hold.key, lost(hold.kind));
                end(id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_restart_notes_what_was_held_once() {
        let folder = tempfile::tempdir().unwrap();
        let dir = folder.path().join("vendetta");
        let holds = BTreeMap::from([
            (
                1,
                Hold {
                    key: "claude:p".into(),
                    kind: Kind::Prompt,
                },
            ),
            (
                2,
                Hold {
                    key: "claude:m".into(),
                    kind: Kind::Brief,
                },
            ),
        ]);
        save_in(&dir, &holds).unwrap();
        let raw = std::fs::read_to_string(dir.join(FILE)).unwrap();
        // Which conversations and of what kind, nothing they said.
        assert_eq!(
            raw,
            r#"[{"key":"claude:p","kind":"prompt"},{"key":"claude:m","kind":"brief"}]"#
        );
        let worker = || {
            let worker = vendetta_instance::Instance::new("worker");
            worker.set_var("XDG_STATE_HOME", folder.path());
            worker
        };
        let kept = || -> Vec<String> { recorded(&dir).into_iter().map(|hold| hold.key).collect() };
        let noted = || -> Vec<(String, String)> {
            let notes = crate::agents::annotations::notes().notes;
            let said = notes.into_iter();
            said.map(|note| (note.conversation_key, note.text))
                .collect()
        };
        worker().run(|| {
            let left = left();
            // One this worker holds before it notes them joins them.
            let own = begin(Kind::Prompt, "claude:new");
            assert_eq!(kept(), ["claude:p", "claude:m", "claude:new"]);
            assert_eq!(noted(), []);
            left.note();
            assert_eq!(
                noted(),
                [
                    ("claude:p".to_owned(), lost(Kind::Prompt).to_owned()),
                    ("claude:m".to_owned(), lost(Kind::Brief).to_owned()),
                ]
            );
            assert_eq!(kept(), ["claude:new"]);
            end(own);
        });
        assert!(kept().is_empty());
        worker().run(|| {
            left().note();
            assert_eq!(noted(), []);
        });
        assert!(lost(Kind::Prompt).contains("first message"));
        assert!(lost(Kind::Brief).contains("brief"));
    }
}
