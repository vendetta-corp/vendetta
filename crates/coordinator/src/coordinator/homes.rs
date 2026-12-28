//! Where the conversations live that were moved, in `chat-homes.json`: keys and terms only. One
//! that never moved has no record, and lives where its key says.
//!
//! Only this changes a term, and it is on the disk before anybody hears of it. A worker is told
//! those it has or had, first on every link: one that comes back from an old disk, or after days,
//! gives and starts nothing of a conversation that lives elsewhere by now
//! (`agents::homes`). Whether its owner may move one is asked where the call is made.

use super::serve::Coordinator;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    path::PathBuf,
    sync::{Mutex, MutexGuard},
};
use vendetta_protocol::{
    conversation_identity,
    rpc::homes::{ChatHome, HomeMove, HomeSettle, HomeState},
    worker_identity,
};

const LIMIT: usize = 8192;

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    version: u64,
    value: Vec<ChatHome>,
    /// The workers whose last link knew of this: any other would go on with a chat that moved.
    knows: BTreeSet<String>,
}

pub struct Homes {
    path: PathBuf,
    saved: Mutex<Saved>,
}

impl Homes {
    pub fn open(path: PathBuf) -> Result<Self> {
        let saved = vendetta_protocol_rt::load_json(&path, super::MAX_STATE)?;
        Ok(Self {
            path,
            saved: Mutex::new(saved),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Saved> {
        self.saved.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn change<T>(&self, change: impl FnOnce(&mut Vec<ChatHome>) -> Result<T>) -> Result<T> {
        let mut saved = self.lock();
        let mut value = saved.value.clone();
        let answer = change(&mut value)?;
        if value != saved.value {
            let next = Saved {
                version: saved.version + 1,
                value,
                knows: saved.knows.clone(),
            };
            self.save(&mut saved, next)?;
        }
        Ok(answer)
    }

    fn save(&self, saved: &mut Saved, next: Saved) -> Result<()> {
        vendetta_protocol_rt::write_private(&self.path, &serde_json::to_vec(&next)?)
            .context("Keep where a chat lives")?;
        *saved = next;
        Ok(())
    }

    /// Worker `id` linked; whether it `knows` where its chats live is noted for when it is off.
    pub fn linked(&self, id: &str, knows: bool) -> Result<()> {
        let mut saved = self.lock();
        if saved.knows.contains(id) == knows {
            return Ok(());
        }
        let mut next = saved.clone();
        match knows {
            true => next.knows.insert(id.to_owned()),
            false => next.knows.remove(id),
        };
        self.save(&mut saved, next)
    }

    fn knows(&self, id: &str) -> bool {
        self.lock().knows.contains(id)
    }

    pub fn version(&self) -> u64 {
        self.lock().version
    }

    /// The version, and those worker `id` has or had.
    pub fn of_worker(&self, id: &str) -> (u64, Vec<ChatHome>) {
        let saved = self.lock();
        let own = |one: &&ChatHome| one.home == id || one.past.iter().any(|past| past == id);
        let own = saved.value.iter().filter(own).cloned().collect();
        (saved.version, own)
    }

    /// Has the conversation that lives at `from` live at `to`. Asked again before that is settled,
    /// it is the same move; back to where it came from is a move too.
    fn begin(&self, conversation: &str, from: &str, to: &str, term: i64) -> Result<ChatHome> {
        self.change(|list| {
            let at = match list.iter().position(|one| one.conversation == conversation) {
                Some(at) => at,
                None => {
                    ensure!(list.len() < LIMIT, "Too many chats were moved");
                    list.push(ChatHome {
                        conversation: conversation.to_owned(),
                        home: from.to_owned(),
                        term: 1,
                        state: HomeState::Settled,
                        past: Vec::new(),
                    });
                    list.len() - 1
                }
            };
            let one = &mut list[at];
            let same = one.state == HomeState::Moving && one.home == to;
            if same && (term == one.term || term + 1 == one.term) {
                return Ok(one.clone());
            }
            ensure!(
                term == one.term && (from == one.home || one.past.iter().any(|past| past == from)),
                "chat_moved: The chat was moved meanwhile"
            );
            ensure!(one.home != to, "The chat is on that computer already");
            let left = std::mem::replace(&mut one.home, to.to_owned());
            one.past.retain(|past| *past != left && past != to);
            one.past.push(left);
            one.term += 1;
            one.state = HomeState::Moving;
            Ok(one.clone())
        })
    }

    /// Worker `id` has all of it: from here on it writes.
    fn settle(&self, id: &str, asked: &HomeSettle) -> Result<ChatHome> {
        self.change(|list| {
            let mut list = list.iter_mut();
            let one = list
                .find(|one| one.conversation == asked.conversation)
                .filter(|one| one.home == id && one.term == asked.term)
                .context("chat_moved: The chat is not moving to this computer")?;
            one.state = HomeState::Settled;
            Ok(one.clone())
        })
    }

    /// Worker `id` was removed: nothing comes back from it.
    pub fn worker_removed(&self, id: &str) -> Result<()> {
        self.change(|list| {
            for one in list.iter_mut() {
                one.past.retain(|past| past != id);
            }
            list.retain(|one| one.home != id || !one.past.is_empty());
            Ok(())
        })
    }
}

/// `home_move`: only between the owner's own workers, that both know what it means.
pub(super) fn begin(coordinator: &Coordinator, params: Value) -> Result<Value> {
    let asked: HomeMove = serde_json::from_value(params)?;
    let (from, conversation) =
        worker_identity(&asked.chat).context("It names no computer's chat")?;
    ensure!(
        conversation_identity(conversation).is_some(),
        "It names no conversation"
    );
    for id in [from, &asked.to] {
        can(coordinator, id)?;
    }
    let home = coordinator
        .homes
        .begin(conversation, from, &asked.to, asked.term)?;
    Ok(serde_json::to_value(home)?)
}

fn can(coordinator: &Coordinator, id: &str) -> Result<()> {
    let registry = &coordinator.registry;
    let Some(name) = registry.name(id).filter(|_| registry.is_owner_worker(id)) else {
        bail!("It is not one of the owner's computers");
    };
    ensure!(
        coordinator.homes.knows(id),
        "worker_unreachable: {name} needs the update"
    );
    Ok(())
}

/// `home_settle`, asked by the worker `id` itself.
pub(super) fn settle(coordinator: &Coordinator, id: &str, params: Value) -> Result<Value> {
    let home = (coordinator.homes).settle(id, &serde_json::from_value(params)?)?;
    Ok(serde_json::to_value(home)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHAT: &str = "vendetta:conversation:v1/3:one/3:two";

    fn open(dir: &tempfile::TempDir) -> Homes {
        Homes::open(dir.path().join("chat-homes.json")).unwrap()
    }

    fn settle(homes: &Homes, id: &str, term: i64) -> Result<ChatHome> {
        let conversation = CHAT.to_owned();
        homes.settle(id, &HomeSettle { conversation, term })
    }

    #[test]
    fn a_move_has_one_term_however_often_it_is_asked_for() {
        let dir = tempfile::tempdir().unwrap();
        let homes = open(&dir);
        let moved = homes.begin(CHAT, "a", "b", 1).unwrap();
        assert_eq!((moved.term, moved.state), (2, HomeState::Moving));
        assert!(moved.is_not_at("a") && moved.is_not_at("b") && !moved.is_not_at("c"));
        let version = homes.version();
        // Its answer was lost, or the owner tries again: by the old term, or the new.
        for term in [1, 2] {
            assert_eq!(homes.begin(CHAT, "a", "b", term).unwrap(), moved);
        }
        assert_eq!(homes.version(), version);
        // Another move by the old term knows nothing of this one.
        assert!(homes.begin(CHAT, "a", "c", 1).is_err());

        assert!(settle(&homes, "a", 2).is_err());
        assert!(settle(&homes, "b", 1).is_err());
        let settled = settle(&homes, "b", 2).unwrap();
        assert!(settled.is_not_at("a") && !settled.is_not_at("b"));
        assert_eq!(settle(&homes, "b", 2).unwrap(), settled);
        assert!(homes.begin(CHAT, "a", "b", 2).is_err());

        // As it was, for a coordinator that restarts.
        let again = open(&dir);
        assert_eq!(again.of_worker("a"), homes.of_worker("a"));
        assert_eq!(again.of_worker("b").1, [settled]);
        assert_eq!(again.of_worker("c").1, []);
    }

    #[test]
    fn a_move_back_is_a_move_too() {
        let dir = tempfile::tempdir().unwrap();
        let homes = open(&dir);
        homes.begin(CHAT, "a", "b", 1).unwrap();
        let back = homes.begin(CHAT, "a", "a", 2).unwrap();
        assert_eq!((back.term, back.home.as_str()), (3, "a"));
        assert_eq!(back.past, ["b"]);
        // B has all of it only now: too late.
        assert!(settle(&homes, "b", 2).is_err());
        assert!(!settle(&homes, "a", 3).unwrap().is_not_at("a"));
    }

    #[test]
    fn a_removed_worker_is_no_former_home() {
        let dir = tempfile::tempdir().unwrap();
        let homes = open(&dir);
        homes.begin(CHAT, "a", "b", 1).unwrap();
        homes.worker_removed("c").unwrap();
        homes.worker_removed("a").unwrap();
        assert_eq!(homes.of_worker("a").1, []);
        assert_eq!(homes.of_worker("b").1.len(), 1);
        homes.worker_removed("b").unwrap();
        assert_eq!(homes.of_worker("b").1, []);
    }

    #[test]
    fn a_worker_is_known_by_its_last_link() {
        let dir = tempfile::tempdir().unwrap();
        let homes = open(&dir);
        assert!(!homes.knows("a"));
        homes.linked("a", true).unwrap();
        assert!(open(&dir).knows("a"));
        homes.linked("a", false).unwrap();
        assert!(!open(&dir).knows("a"));
    }
}
