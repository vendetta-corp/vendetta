//! Closing terminals and deleting conversations with their topics and chats:
//! building a plan ([`Deletion`]) from the worker's own state and carrying out
//! one the owner confirmed.
use crate::{
    agents::discovery::{Monitor, State},
    agents::history::Recorded as _,
    agents::lifecycle::{ChatsChanged, chats_unchanged},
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
use vendetta_protocol::rpc::deletions::{DELETE_GOES_ON, DeletedConversation};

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
        anyhow::ensure!(!taken(&going), "{DELETE_GOES_ON}; look again in a moment");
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

/// The process that goes with `entry`: none when it went on to another conversation, whose it is.
fn own_process(entry: &crate::agents::history::Entry) -> Option<String> {
    let another = entry.exited && crate::agents::history::went_on(entry);
    (!another).then(|| crate::agents::lifecycle::process(entry))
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
                    Some(crate::agents::lifecycle::conversation(entry)),
                    own_process(entry),
                ]
            })
            .flatten()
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

/// Refused as the owner keeps a conversation of the plan by now.
#[derive(Debug)]
pub struct NowKept;

impl std::fmt::Display for NowKept {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str("owner_only: the owner keeps this conversation")
    }
}

impl std::error::Error for NowKept {}

/// Runs `delete` of conversations `gone`, run by `processes`, and drops their
/// kept marks. With `unless_kept` both under the marks' own lock, refused as
/// [`NowKept`] when one is marked: a mark set meanwhile stops it, or comes
/// after it and finds the conversation gone.
fn unmarked<T>(
    unless_kept: bool,
    gone: &[String],
    processes: &[String],
    delete: impl FnOnce() -> Result<T>,
) -> Result<T> {
    let its = |key: &str| gone.iter().chain(processes).any(|deleted| deleted == key);
    if unless_kept {
        return crate::agents::kept::update(|kept| {
            if kept.iter().any(|key| its(key)) {
                return Err(NowKept.into());
            }
            delete()
        });
    }
    let deleted = delete()?;
    let _ = crate::agents::kept::update(|kept| Ok(crate::agents::kept::forget(kept, its)));
    Ok(deleted)
}

/// Rebuilds a confirmed plan from the current state and carries it out
/// only if it is unchanged, and with `unless_kept` only if none of it is kept
/// ([`NowKept`]). Why what one of its conversations was doing goes on, when it does.
pub fn carry_out(
    confirmed: &Deletion,
    terminals: &Terminals,
    chooser: u32,
    unless_kept: bool,
) -> Result<Option<String>> {
    let (continues, gone) = carry_out_told(confirmed, terminals, chooser, unless_kept)?;
    for gone in &gone {
        forget_log(&gone.conversation);
    }
    tell(&gone);
    Ok(continues)
}

/// A chat and the process it is bound to, as an earlier try of a deletion found it.
pub type SeenChat = (String, vendetta_protocol::TopicRef);

/// Runs `delete`, which plans and carries out what nobody was shown the chats of, again while a
/// chat was bound between the two, as one of an agent that just started is: nothing was deleted
/// then, and the next plan has it. Each try gets the chats the one before saw, which its plan must
/// still have ([`has_seen`]). One let go refuses: its conversation may run again.
pub fn with_chats_of_now<T>(mut delete: impl FnMut(&[SeenChat]) -> Result<T>) -> Result<T> {
    const TRIES: usize = 5;
    let mut seen = Vec::new();
    for _ in 1..TRIES {
        let done = delete(&seen);
        match done.as_ref().err().and_then(|error| error.downcast_ref()) {
            Some(ChatsChanged { added: true, now }) => seen.clone_from(now),
            _ => return done,
        }
    }
    delete(&seen)
}

/// Refuses a plan made again that lacks a chat `seen` before, or has a process without one: the
/// conversation may run in it again.
pub fn has_seen(plan: &Deletion, seen: &[SeenChat]) -> Result<()> {
    if seen.is_empty() {
        return Ok(());
    }
    let mut left: Vec<&SeenChat> = seen.iter().collect();
    let known = plan.entries.iter().all(|(entry, bound)| {
        let process = crate::agents::lifecycle::process(entry);
        left.retain(|(its, chat)| *its != process || !bound.contains(chat));
        seen.iter().any(|(its, _)| *its == process)
    });
    let refused = ChatsChanged {
        added: false,
        now: Vec::new(),
    };
    anyhow::ensure!(known && left.is_empty(), refused);
    Ok(())
}

/// [`carry_out`] of a removed sandbox's: what was said in it stays in the message log, until its
/// owner deletes the chat.
pub fn carry_out_removed(confirmed: &Deletion, terminals: &Terminals, chooser: u32) -> Result<()> {
    let (_, gone) = carry_out_told(confirmed, terminals, chooser, false)?;
    tell(&gone);
    Ok(())
}

/// A conversation deleted that left no entry to plan with, only what Vendetta
/// holds of it: forgotten, and told as [`carry_out`] tells its own.
pub fn forgotten(conversation: &str, processes: Vec<String>, unless_kept: bool) -> Result<()> {
    let gone = [conversation.to_owned()];
    unmarked(unless_kept, &gone, &processes, || {
        forget(&gone, &processes);
        Ok(())
    })?;
    let [conversation] = gone;
    forget_log(&conversation);
    tell(&[DeletedConversation {
        conversation,
        processes,
    }]);
    Ok(())
}

fn tell(gone: &[DeletedConversation]) {
    if let Some(hook) = DELETED.get() {
        hook(gone);
    }
}

/// [`carry_out`] of what the coordinator told of itself: the conversations
/// deleted come back instead of being told again. The log stays as it is: the deletion told of
/// took its rows, or, of a removed sandbox, left them.
pub fn carry_out_told(
    confirmed: &Deletion,
    terminals: &Terminals,
    chooser: u32,
    unless_kept: bool,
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
    if serde_json::to_value(&fresh)? != serde_json::to_value(confirmed)? {
        let now: Vec<_> = (fresh.entries.iter())
            .map(|(_, bound)| bound.clone())
            .collect();
        chats_unchanged(&now, &confirmed.entries)?;
        anyhow::bail!("Selected panes changed; review a fresh confirmation");
    }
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
    let gone: Vec<String> = fresh
        .entries
        .iter()
        .map(|(entry, _)| crate::agents::lifecycle::conversation(entry))
        .collect();
    // Before the history of it goes.
    let own: Vec<Option<String>> = fresh
        .entries
        .iter()
        .map(|(entry, _)| own_process(entry))
        .collect();
    let processes: Vec<String> = own.iter().flatten().cloned().collect();
    unmarked(unless_kept, &gone, &processes, || {
        fresh.execute(terminals, chooser)
    })
    .inspect_err(|_| {
        for (key, ..) in &stopped {
            stopping::forget(key);
        }
    })?;
    forget(&gone, &processes);
    let gone = gone
        .into_iter()
        .zip(own)
        .map(|(conversation, process)| DeletedConversation {
            conversation,
            processes: process.into_iter().collect(),
        })
        .collect();
    Ok((continues, gone))
}

/// Forgets what Vendetta holds, but for kept marks ([`unmarked`]), of deleted conversations `gone`, run by
/// `processes`: their teams, mutes, order, pins, creation times, early keys, folders, notes, grants, declarations, messages, and pictures.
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
    crate::agents::folders::forget(gone);
    let _ = crate::agents::pins::update(|pins| {
        pins.forget(|key| gone.iter().chain(processes).any(|deleted| deleted == key));
        Ok(())
    });
    let _ = crate::agents::kept::EPHEMERAL.update(|ephemeral| {
        Ok(crate::agents::kept::forget(ephemeral, |key| {
            gone.iter().chain(processes).any(|deleted| deleted == key)
        }))
    });
    // A declared agent whose conversation the owner deleted is paused, and
    // starts fresh when they start it again.
    let deleted: Vec<String> = gone.iter().chain(processes).cloned().collect();
    let _ = crate::agents::bindings::forget_conversations(&deleted);
    // Their drawn pictures.
    crate::agents::pictures::forget(&deleted);
    // Notes, grants, and workflow roles, above agents.
    crate::agents::above::above().forget(gone, processes);
}

/// Its rows in the message log; the harness's own files stay.
fn forget_log(conversation: &str) {
    let _ = crate::agents::message_log::forget(&[conversation.to_owned()]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::lifecycle;

    fn within(conversations: &[&str], limit: Duration) -> Result<Deleting> {
        let conversations = conversations.iter().map(|one| (*one).to_owned());
        Deleting::within(conversations.collect(), limit)
    }

    #[test]
    fn a_turn_takes_all_its_conversations_or_none_and_waits_no_longer_than_its_limit() {
        let first = within(&["a"], Duration::ZERO).unwrap();
        let waited = Instant::now();
        let refused = within(&["b", "a"], Duration::from_millis(50)).unwrap_err();
        assert!(waited.elapsed() >= Duration::from_millis(50));
        assert!(refused.to_string().contains("still going on"), "{refused}");
        // The one it could have had was never taken.
        drop(within(&["b"], Duration::ZERO).unwrap());
        assert!(Deleting::now("a").is_err());
        drop(first);
        // One named twice, as of two processes, is one turn.
        within(&["b", "a", "a"], Duration::ZERO).unwrap();
        Deleting::now("a").unwrap();
    }

    #[test]
    fn two_selections_of_the_same_conversations_never_stop_each_other() {
        std::thread::scope(|scope| {
            for order in [["a", "b"], ["b", "a"]] {
                scope.spawn(move || {
                    for _ in 0..2000 {
                        within(&order, Duration::from_secs(20)).unwrap();
                    }
                });
            }
        });
    }

    /// What a deletion does with the chats each try finds as it plans and as it carries out, on
    /// another worker's conversation: its processes are taken as exited here. The tries it took.
    fn tries(found: &[[&[(&str, &str)]; 2]]) -> (Result<()>, usize) {
        let worker = |key: &str| vendetta_protocol::worker_key(&"1".repeat(16), key).unwrap();
        let conversation = vendetta_protocol::conversation_key("boot", "fixture", 1, "1", "a");
        let entries = |chats: &[(&str, &str)]| -> Vec<_> {
            let mut processes: Vec<&str> = chats.iter().map(|(process, _)| *process).collect();
            processes.dedup();
            (processes.into_iter())
                .map(|start| {
                    let process = vendetta_protocol::process_key("boot", "fixture", 1, start);
                    let entry = lifecycle::exited_entry(&worker(&conversation), &worker(&process));
                    let its = chats.iter().filter(|(process, _)| *process == start);
                    let bound = its.map(|(_, thread)| vendetta_protocol::TopicRef {
                        account: "native".into(),
                        owner: "owner".into(),
                        destination: vendetta_protocol::Destination {
                            channel: "owner".into(),
                            thread: Some((*thread).into()),
                            group: None,
                        },
                        service: "app".into(),
                    });
                    (entry.unwrap(), bound.collect::<Vec<_>>())
                })
                .collect()
        };
        let mut tried = 0;
        let done = with_chats_of_now(|seen| {
            let [planned, now] = found[tried];
            tried += 1;
            let mut plan = vendetta_protocol_rt::deletion::new("", vec![], &[], vec![]);
            plan.entries = entries(planned);
            has_seen(&plan, seen)?;
            let now: Vec<_> = (plan.entries.iter())
                .map(|(entry, _)| {
                    let mut its = entries(now);
                    its.retain(|(one, _)| lifecycle::process(one) == lifecycle::process(entry));
                    its.pop().map_or_else(Vec::new, |(_, bound)| bound)
                })
                .collect();
            Ok(chats_unchanged(&now, &plan.entries)?)
        });
        (done, tried)
    }

    #[test]
    fn a_deletion_planned_again_only_ever_finds_more_chats_of_the_same_processes() {
        let (a, ab) = (&[("1", "a")][..], &[("1", "a"), ("1", "b")][..]);
        let gone = &[("1", "b")][..];
        let refused = |found: &[[&[(&str, &str)]; 2]], after: usize| {
            let (done, tried) = tries(found);
            assert!(done.unwrap_err().is::<ChatsChanged>());
            assert_eq!(tried, after);
        };
        // One more is there by the next try.
        let (done, tried) = tries(&[[a, ab], [ab, ab]]);
        done.unwrap();
        assert_eq!(tried, 2);
        // Bound and let go, before the next plan or within it, though another comes for it.
        refused(&[[a, ab], [a, a]], 2);
        refused(&[[a, ab], [ab, a]], 2);
        refused(&[[a, ab], [gone, gone]], 2);
        // With another process by then, all of them or one of its own.
        refused(&[[a, ab], [&[("2", "a"), ("2", "b")], &[]]], 2);
        refused(&[[a, ab], [&[("1", "a"), ("1", "b"), ("2", "c")], &[]]], 2);
        // Another each time: never deleted.
        let all: Vec<(&str, &str)> = ["a", "b", "c", "d", "e", "f"].map(|t| ("1", t)).into();
        let more: Vec<_> = (1..=5).map(|n| [&all[..n], &all[..=n]]).collect();
        refused(&more, 5);
    }

    /// A conversation with no entry left to plan with is told all the same: the
    /// coordinator's app may hold a chat of it.
    #[test]
    fn a_conversation_only_forgotten_is_told_as_deleted() {
        crate::agents::above::stand_in();
        static TOLD: std::sync::Mutex<Vec<DeletedConversation>> = std::sync::Mutex::new(Vec::new());
        on_deleted(|gone| TOLD.lock().unwrap().extend_from_slice(gone));
        forgotten("c", vec!["p".into(), "q".into()], false).unwrap();
        assert_eq!(
            *TOLD.lock().unwrap(),
            [DeletedConversation {
                conversation: "c".into(),
                processes: vec!["p".into(), "q".into()],
            }]
        );
    }
}
