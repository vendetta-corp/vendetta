//! Closing terminals and deleting conversations with their topics and chats:
//! building a plan ([`Deletion`]) from the worker's own state and carrying out
//! one the owner confirmed.
use crate::{
    agents::discovery::{Monitor, State},
    agents::history::Recorded as _,
    agents::stopping,
    terminals::terminal::{Terminal, Terminals},
};
use anyhow::Result;
use std::{
    collections::HashSet,
    sync::{Condvar, Mutex},
    time::{Duration, Instant},
};
use vendetta_harness::wire::Process;
pub use vendetta_protocol::deletion::{Deletion, Kind};
use vendetta_protocol::rpc::deletions::DeletedConversation;

/// What the worker does once conversations are deleted, past their own
/// chats: tells the fleet, so the coordinator's app deletes its chats of them.
static DELETED: std::sync::OnceLock<fn(&[DeletedConversation])> = std::sync::OnceLock::new();

/// Sets [`DELETED`]'s hook, once per process.
pub fn on_deleted(hook: fn(&[DeletedConversation])) {
    let _ = DELETED.set(hook);
}

vendetta_instance::instance_local! {
    /// The conversations being deleted here.
    static DELETING: (Mutex<HashSet<String>>, Condvar) = (Mutex::default(), Condvar::new());
}

/// How long a Delete waits for another of the same conversation. Below what its
/// callers wait: the coordinator a minute, for more than one conversation.
const TURN: Duration = Duration::from_secs(30);

/// The turn of conversations to be deleted, until dropped.
#[derive(Debug)]
pub struct Deleting(Vec<String>);

impl Deleting {
    /// Its turn, once no other deletion of it goes on here: a second Delete, or
    /// the coordinator's of its chats. What there is to delete is read only after.
    pub fn begin(conversation: &str) -> Result<Self> {
        Self::within(
            vec![conversation.to_owned()],
            vendetta_protocol::deadline("DELETE_TURN", TURN),
        )
    }

    /// [`Self::begin`] without waiting: an error while another deletion of it goes on.
    pub fn now(conversation: &str) -> Result<Self> {
        Self::within(vec![conversation.to_owned()], Duration::ZERO)
    }

    /// [`Self::begin`] of all the plan's conversations in one step: with some of
    /// them taken first, two plans could each wait for the other's.
    pub fn all_of(plan: &Deletion) -> Result<Self> {
        let entries = plan.entries.iter();
        Self::within(
            entries
                .map(|(entry, _)| crate::agents::lifecycle::conversation(entry))
                .collect(),
            vendetta_protocol::deadline("DELETE_TURN", TURN),
        )
    }

    fn within(conversations: Vec<String>, limit: Duration) -> Result<Self> {
        let (going, ended) = &*DELETING;
        let taken = |going: &HashSet<String>| conversations.iter().any(|one| going.contains(one));
        let going = going.lock().unwrap_or_else(|poison| poison.into_inner());
        let (mut going, _) = ended
            .wait_timeout_while(going, limit, |going| taken(going))
            .unwrap_or_else(|poison| poison.into_inner());
        anyhow::ensure!(
            !taken(&going),
            "Another Delete of this conversation is still going on; look again in a moment"
        );
        going.extend(conversations.iter().cloned());
        Ok(Self(conversations))
    }
}

impl Drop for Deleting {
    fn drop(&mut self) {
        let (going, ended) = &*DELETING;
        let mut going = going.lock().unwrap_or_else(|poison| poison.into_inner());
        going.retain(|one| !self.0.contains(one));
        ended.notify_all();
    }
}

/// Whether `conversation` was deleted here for good, as by the Delete whose turn
/// was before.
pub fn gone(conversation: &str) -> Result<bool> {
    Ok(!crate::agents::history::deleted_for_good(&[conversation])?.is_empty())
}

/// What is left to do of a confirmed plan once it has its turn: without the
/// conversations deleted for good meanwhile, and none when they were all of
/// it and none of its panes is there any more.
pub fn left_of(mut plan: Deletion, terminals: &Terminals) -> Result<Option<Deletion>> {
    let keys: Vec<String> = plan
        .entries
        .iter()
        .map(|(entry, _)| crate::agents::lifecycle::conversation(entry))
        .collect();
    let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
    let gone = crate::agents::history::deleted_for_good(&keys)?;
    if gone.is_empty() {
        return Ok(Some(plan));
    }
    plan.entries
        .retain(|(entry, _)| !gone.contains(&crate::agents::lifecycle::conversation(entry)));
    if !plan.entries.is_empty() {
        return Ok(Some(plan));
    }
    let panes = if plan.panes.is_empty() {
        Vec::new()
    } else {
        vendetta_protocol_rt::deletion::pane_keys(&plan.targets, &terminals.panes()?)
    };
    let stay = plan.panes.iter().any(|pane| panes.contains(pane));
    Ok(stay.then_some(plan))
}

/// A plan for `targets` and `entries`, with the topics and chats bound to each.
pub fn planned(
    server: &str,
    targets: Vec<(Kind, vendetta_protocol::pane::TerminalRef)>,
    panes: &[crate::terminals::terminal::Pane],
    entries: Vec<crate::agents::history::Entry>,
) -> Result<Deletion> {
    let entries = entries
        .into_iter()
        .map(|entry| {
            let bound = crate::agents::lifecycle::bound(&entry)?;
            Ok((entry, bound))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(vendetta_protocol_rt::deletion::new(
        server, targets, panes, entries,
    ))
}

/// Deleting one exited conversation from the history, with its topics
/// and chats; it closes no terminal.
pub fn exited(server: &str, entry: crate::agents::history::Entry) -> Result<Deletion> {
    anyhow::ensure!(entry.exited, "Only an exited conversation can be deleted");
    planned(server, Vec::new(), &[], vec![entry])
}

/// Whether the plan deletes a conversation the owner keeps.
pub fn holds_kept(plan: &Deletion) -> Result<bool> {
    let kept = crate::agents::kept::checked().map_err(anyhow::Error::msg)?;
    Ok(plan.entries.iter().any(|(entry, _)| {
        crate::agents::kept::is_kept(
            &kept,
            &crate::agents::lifecycle::conversation(entry),
            &crate::agents::lifecycle::process(entry),
        )
    }))
}

/// What only the worker does with a plan: check it against the live state
/// and carry it out.
trait Carry {
    fn validate(&self, terminals: &Terminals, chooser: u32) -> Result<()>;
    fn execute(&self, terminals: &Terminals, chooser: u32) -> Result<()>;
}

impl Carry for Deletion {
    fn validate(&self, terminals: &Terminals, chooser: u32) -> Result<()> {
        for (entry, _) in &self.entries {
            if entry.exited {
                anyhow::ensure!(
                    entry.process_exited(),
                    "An archived process is still running; refresh selection"
                );
            }
        }
        if self.targets.is_empty() && self.scopes.is_empty() {
            return Ok(());
        }
        let mut panes = terminals.panes()?;
        Monitor::default().refresh(&mut panes);
        anyhow::ensure!(
            self.targets
                .iter()
                .all(|(_, target)| panes.iter().any(|pane| pane.server == target.server)),
            "Terminal changed; review a fresh confirmation"
        );
        vendetta_protocol_rt::deletion::validate_members(self, &panes)?;
        anyhow::ensure!(
            vendetta_protocol_rt::deletion::pane_keys(&self.targets, &panes) == self.panes,
            "Selected panes changed; review a fresh confirmation"
        );
        let processes = crate::agents::discovery::processes();
        let mut pid = chooser;
        for _ in 0..128 {
            anyhow::ensure!(
                !self
                    .panes
                    .iter()
                    .any(|(_, _, selected, _)| *selected == pid),
                "Cannot close the chooser or an ancestor terminal"
            );
            let Some((parent, _)) = processes.get(&pid) else {
                break;
            };
            if *parent == pid {
                break;
            }
            pid = *parent;
        }
        let live = crate::agents::history::live_entries(&panes, &[]);
        let mut expected: Vec<_> = self
            .entries
            .iter()
            .filter(|(entry, _)| !entry.exited)
            .map(|(entry, _)| (entry.agent_key(), entry.session_id.clone()))
            .collect();
        let mut actual: Vec<_> = live
            .iter()
            .filter(|entry| {
                !entry.exited
                    && panes
                        .iter()
                        .any(|pane| Self::contains(&self.targets, pane) && entry.matches_pane(pane))
            })
            .map(|entry| (entry.agent_key(), entry.session_id.clone()))
            .collect();
        expected.sort();
        expected.dedup();
        actual.sort();
        actual.dedup();
        anyhow::ensure!(
            actual == expected,
            "Selected conversations changed; review a fresh confirmation"
        );
        Ok(())
    }

    /// Carries out the plan for the chooser process `chooser`, which, with its
    /// ancestors, is never closed.
    fn execute(&self, terminals: &Terminals, chooser: u32) -> Result<()> {
        self.validate(terminals, chooser)?;
        let directory = crate::agents::lifecycle::directory();
        let requests = crate::agents::lifecycle::prepare(&directory, &self.entries)?;
        // A declared agent the owner closes is paused before its pane goes,
        // so its exit is never taken for one to resume.
        let keys: Vec<String> = self
            .entries
            .iter()
            .flat_map(|(entry, _)| {
                [
                    crate::agents::lifecycle::conversation(entry),
                    crate::agents::lifecycle::process(entry),
                ]
            })
            .collect();
        // Unreadable declared agents never block the owner's deletion: then
        // nothing restarts one either.
        let paused =
            crate::agents::bindings::pause(&keys.iter().map(String::as_str).collect::<Vec<_>>())
                .unwrap_or_else(|error| {
                    eprintln!("Declared agents unreadable; deleting without pausing: {error:#}");
                    Vec::new()
                });
        // The agents no close has gone out to yet (an exited one never needs
        // one): only theirs is a pause to take back if this fails. One whose
        // close went out stays paused, exited by now or not.
        let mut unclosed: Vec<(String, String)> = self
            .entries
            .iter()
            .map(|(entry, _)| {
                (
                    crate::agents::lifecycle::conversation(entry),
                    crate::agents::lifecycle::process(entry),
                )
            })
            .collect();
        let result = (|| {
            let original = if self.targets.is_empty() {
                Vec::new()
            } else {
                terminals.panes()?
            };
            // Revalidate after durable preparation, before the first local mutation.
            self.validate(terminals, chooser)?;
            let mut remaining = self.clone();
            for (kind, target) in &self.targets {
                if !remaining
                    .targets
                    .iter()
                    .any(|(_, pending)| pending == target)
                {
                    continue;
                }
                remaining.validate(terminals, chooser)?;
                let target_scope = [(*kind, target.clone())];
                let selected: HashSet<_> = original
                    .iter()
                    .filter(|pane| Self::contains(&target_scope, pane))
                    .map(|pane| (pane.server.as_str(), pane.id.as_str()))
                    .collect();
                terminals.close((*kind).into(), target)?;
                remaining.targets.retain(|(_, pending)| {
                    pending != target
                        && !pending.target.rsplit_once('.').is_some_and(|(_, id)| {
                            selected.contains(&(pending.server.as_str(), id))
                        })
                });
                remaining.panes.retain(|(server, id, _, _)| {
                    !selected.contains(&(server.as_str(), id.as_str()))
                });
                remaining.scoped_members.retain(|(server, _, id, _, _, _)| {
                    !selected.contains(&(server.as_str(), id.as_str()))
                });
                remaining.entries.retain(|(entry, _)| {
                    entry.exited
                        || !selected.contains(&(entry.server.as_str(), entry.pane.as_str()))
                });
                unclosed = remaining
                    .entries
                    .iter()
                    .map(|(entry, _)| {
                        (
                            crate::agents::lifecycle::conversation(entry),
                            crate::agents::lifecycle::process(entry),
                        )
                    })
                    .collect();
            }
            let deadline = Instant::now() + Duration::from_secs(2);
            while self
                .entries
                .iter()
                .any(|(entry, _)| !entry.process_exited())
                && Instant::now() < deadline
            {
                std::thread::sleep(Duration::from_millis(20));
            }
            anyhow::ensure!(
                self.entries.iter().all(|(entry, _)| entry.process_exited()),
                "Local close was not confirmed; topic and chat cleanup remains blocked"
            );
            for (entry, _) in &self.entries {
                // A sandbox's or another worker's entry is in its own
                // history, which it deleted.
                if entry.elsewhere() {
                    continue;
                }
                let mut exited = entry.clone();
                exited.exited = true;
                crate::agents::history::delete(&exited)?;
            }
            for request in &requests {
                crate::agents::lifecycle::recover_prepared(&directory, request)?;
            }
            Ok(())
        })();
        if result.is_err() {
            // Only a close that never went out or was refused takes back its pause.
            let unclosed: Vec<String> = unclosed
                .into_iter()
                .flat_map(|(conversation, process)| [conversation, process])
                .collect();
            let _ = crate::agents::bindings::unpause(&paused, &unclosed);
            for request in &requests {
                if !crate::agents::lifecycle::recover_prepared(&directory, request).unwrap_or(false)
                {
                    let _ = crate::agents::lifecycle::transition(
                        &directory,
                        &request.id,
                        crate::agents::lifecycle::State::Prepared,
                        crate::agents::lifecycle::State::Blocked,
                    );
                }
            }
        }
        result
    }
}

/// Rebuilds a confirmed plan from the current state and carries it out
/// only if it is unchanged. Why what one of its conversations was doing goes
/// on, when it does.
pub fn carry_out(
    confirmed: &Deletion,
    terminals: &Terminals,
    chooser: u32,
) -> Result<Option<String>> {
    let (continues, gone) = carry_out_told(confirmed, terminals, chooser)?;
    tell(&gone);
    Ok(continues)
}

/// A conversation deleted that left no entry to plan with, only what Vendetta
/// holds of it: forgotten, and told as [`carry_out`] tells its own.
pub fn forgotten(conversation: &str, processes: Vec<String>) {
    let gone = [conversation.to_owned()];
    forget(&gone, &processes);
    let [conversation] = gone;
    tell(&[DeletedConversation {
        conversation,
        processes,
    }]);
}

fn tell(gone: &[DeletedConversation]) {
    if let Some(hook) = DELETED.get() {
        hook(gone);
    }
}

/// [`carry_out`] of what the coordinator told of itself: the conversations
/// deleted come back instead of being told again.
pub fn carry_out_told(
    confirmed: &Deletion,
    terminals: &Terminals,
    chooser: u32,
) -> Result<(Option<String>, Vec<DeletedConversation>)> {
    let server = terminals.server_key()?;
    let mut panes = terminals.panes()?;
    Monitor::default().refresh(&mut panes);
    let mut fresh = planned(
        &server,
        confirmed.targets.clone(),
        &panes,
        confirmed
            .entries
            .iter()
            .map(|(entry, _)| entry.clone())
            .collect(),
    )?;
    fresh.scoped_members = vendetta_protocol_rt::deletion::scope_members(&confirmed.scopes, &panes);
    fresh.scopes = confirmed.scopes.clone();
    anyhow::ensure!(
        serde_json::to_value(&fresh)? == serde_json::to_value(confirmed)?,
        "Selected panes changed; review a fresh confirmation"
    );
    vendetta_protocol_rt::deletion::validate_members(&fresh, &panes)?;
    // Before anything ends: one refused leaves every agent at its work.
    fresh.validate(terminals, chooser)?;
    let stopped: Vec<(String, Process, &crate::agents::history::Entry)> = fresh
        .entries
        .iter()
        .filter(|(entry, _)| !entry.exited && !entry.process_exited())
        .map(|(entry, _)| {
            let process = Process {
                pid: entry.pid,
                start: entry.process_start.clone(),
            };
            (crate::agents::lifecycle::process(entry), process, entry)
        })
        .collect();
    let begun: Vec<(&str, &str, &Process)> = stopped
        .iter()
        .map(|(key, process, entry)| (key.as_str(), entry.provider.as_str(), process))
        .collect();
    let mut continues = None;
    for (ended, (_, _, entry)) in stopping::begin_all(&begun, terminals).iter().zip(&stopped) {
        let idle = matches!(entry.state, State::Idle | State::Input | State::Limited);
        let its = ended.and_then(|ended| ended.continues(idle));
        continues = continues.or(its.map(str::to_owned));
    }
    fresh.execute(terminals, chooser).inspect_err(|_| {
        for (key, ..) in &stopped {
            stopping::forget(key);
        }
    })?;
    let gone: Vec<String> = fresh
        .entries
        .iter()
        .map(|(entry, _)| crate::agents::lifecycle::conversation(entry))
        .collect();
    let processes: Vec<String> = fresh
        .entries
        .iter()
        .map(|(entry, _)| crate::agents::lifecycle::process(entry))
        .collect();
    forget(&gone, &processes);
    let gone = gone
        .into_iter()
        .zip(processes)
        .map(|(conversation, process)| DeletedConversation {
            conversation,
            processes: vec![process],
        })
        .collect();
    Ok((continues, gone))
}

/// Forgets what Vendetta holds of deleted conversations `gone`, run by
/// `processes`: their teams, mutes, order, pins, creation times, early keys, notes, grants, keeps, declarations, messages, and pictures.
fn forget(gone: &[String], processes: &[String]) {
    // A deleted conversation leaves its team; a deleted manager's members are free.
    let changed = crate::agents::teams::update(|teams| {
        let before = teams.clone();
        teams.forget(|key| gone.iter().any(|deleted| deleted == key));
        Ok(crate::agents::shared::Shared::dropped(&before, teams))
    });
    for dropped in changed.unwrap_or_default() {
        eprintln!("Teams: {dropped}: its conversation was deleted");
    }
    let _ = crate::agents::mutes::update(|mutes| {
        crate::agents::kept::forget(mutes, |key| gone.iter().any(|deleted| deleted == key));
        Ok(())
    });
    let _ = crate::agents::order::update(|order| {
        crate::agents::order::forget(order, |key| {
            gone.iter().chain(processes).any(|deleted| deleted == key)
        });
        Ok(())
    });
    let _ = crate::agents::created::update(|created| {
        Ok(crate::agents::created::forget(created, |key| {
            gone.iter().chain(processes).any(|deleted| deleted == key)
        }))
    });
    let _ = crate::agents::early_keys::forget(gone);
    let _ = crate::agents::pins::update(|pins| {
        pins.forget(|key| gone.iter().chain(processes).any(|deleted| deleted == key));
        Ok(())
    });
    for store in [&crate::agents::kept::KEPT, &crate::agents::kept::EPHEMERAL] {
        let _ = store.update(|kept| {
            crate::agents::kept::forget(kept, |key| {
                gone.iter().chain(processes).any(|deleted| deleted == key)
            });
            Ok(())
        });
    }
    // A declared agent whose conversation the owner deleted is paused, and
    // starts fresh when they start it again.
    let deleted: Vec<String> = gone.iter().chain(processes).cloned().collect();
    let _ = crate::agents::bindings::forget_conversations(&deleted);
    // Their rows in the message log; the harness's own files stay.
    let _ = crate::agents::message_log::forget(gone);
    // Their drawn pictures.
    crate::agents::pictures::forget(&deleted);
    // Notes, grants, and workflow roles, above agents.
    crate::agents::above::above().forget(gone, processes);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A conversation with no entry left to plan with is told all the same: the
    /// coordinator's app may hold a chat of it.
    #[test]
    fn a_conversation_only_forgotten_is_told_as_deleted() {
        crate::agents::above::stand_in();
        static TOLD: std::sync::Mutex<Vec<DeletedConversation>> = std::sync::Mutex::new(Vec::new());
        on_deleted(|gone| TOLD.lock().unwrap().extend_from_slice(gone));
        forgotten("c", vec!["p".into(), "q".into()]);
        assert_eq!(
            *TOLD.lock().unwrap(),
            [DeletedConversation {
                conversation: "c".into(),
                processes: vec!["p".into(), "q".into()],
            }]
        );
    }
}
