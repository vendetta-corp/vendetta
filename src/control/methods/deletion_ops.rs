//! Conversation deletion, kept/ephemeral marking, and process-exit verification helpers.

use super::{
    CalledBy, Context, Control, Duration, Instant, MAX_TEAM_CALL, Result, bail, conversation_of,
    discovery, ensure, history, process_identity,
};
use serde_json::{Value, json};
use std::collections::HashSet;
use vendetta_agents::agents::deletion::{self, Deleting};
use vendetta_protocol::rpc::group_chats::HARNESS;

/// A new handle or disappearing discovery result is not proof of process exit.
/// Both keys must name the same provider, and the replacement must be live.
/// Whether the exact process `key` names is proven exited: a host process
/// from another boot, or whose pid no longer runs with its start time; a
/// sandbox's process once its project is no longer a sandbox project (its
/// container went with it). Also whether that is why. Never a peer's.
pub(super) fn process_gone(key: &str) -> Result<(bool, bool)> {
    if let Some((sandbox, _)) = vendetta_protocol::sandbox_identity(key) {
        let state = vendetta_protocol_rt::state_directory();
        let recorded =
            vendetta_people::people::sandboxes::projects::read(&state)?.contains_key(sandbox);
        return Ok((!recorded, !recorded));
    }
    let Some((boot, _, pid, start)) = process_identity(key) else {
        return Ok((false, false));
    };
    Ok((
        boot != vendetta_ui_common::process::boot_id() || history::process_exited(pid, start),
        false,
    ))
}

pub(super) fn replaced_process_exited(previous: &str, current: &str) -> bool {
    let Some((old_boot, old_provider, old_pid, old_start)) = process_identity(previous) else {
        return false;
    };
    let Some((boot, provider, pid, start)) = process_identity(current) else {
        return false;
    };
    let valid_boot = |value: &str| {
        value.len() == 36
            && value.bytes().enumerate().all(|(index, byte)| {
                if matches!(index, 8 | 13 | 18 | 23) {
                    byte == b'-'
                } else {
                    byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)
                }
            })
    };
    previous != current
        && old_provider == provider
        && valid_boot(old_boot)
        && boot == vendetta_ui_common::process::boot_id()
        && discovery::process_start(pid) == start
        && (old_boot != boot || history::process_exited(old_pid, old_start))
}

/// A history entry's process (boot, provider, pid, start) and conversation.
pub(super) type ArchiveKey = ((String, String, u32, String), String);

/// Whether the coordinator knows of a deletion, whose app may hold more chats
/// of the conversation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Told {
    /// It asked for this one: telling it again would go round for ever.
    Already,
    /// Deleted here, whoever asked, over the coordinator's link too: this
    /// worker tells it.
    NotYet,
}

const KEPT: &str = "It is kept; stop keeping it first";
const LEADS: &str = "It manages a team that still has members; delete or release them first";
const UNLISTED: &str = "It still runs where Vendetta can't see it; end it there, then delete it";
/// How long a delete waits for a process no listing has to exit;
/// `VENDETTA_TEST_DELETE_EXIT_MS` in a test.
const EXITING: Duration = Duration::from_secs(5);
const KEPT_MEANWHILE: &str = "It was stopped, but its chat stays: it was kept meanwhile";

/// Whether anything was said to `conversation` after `asked_ms`, or waits to be; an error is that
/// it can't be told.
fn told_since(conversation: &str, asked_ms: i64) -> Result<bool> {
    use vendetta_agents::agents::{message_log, prompts};
    Ok(prompts::waits_since(conversation, asked_ms)
        || message_log::told_since(conversation, asked_ms)?)
}

/// What became of `conversation`, whose agents are `running`, after `asked_ms`: none when nothing
/// did; an error is that it can't be told.
fn used_since(
    conversation: &str,
    running: &[Value],
    asked_ms: i64,
) -> Result<Option<&'static str>> {
    if told_since(conversation, asked_ms)? {
        return Ok(Some("It was used after that"));
    }
    let mut starts = running.iter().filter_map(|agent| {
        let (boot, _, _, start) = process_identity(agent["process_key"].as_str()?)?;
        history::started_ms(boot, start)
    });
    let again = starts.any(|at| at >= asked_ms) || history::started_since(conversation, asked_ms)?;
    Ok(again.then_some("It was started again after that"))
}

impl Control {
    /// Deletes an agent: the owner any but the Master, a manager a member of
    /// its own team it no longer needs. Stops it, if live, with one SIGTERM
    /// once confirmed idle, then deletes the exited conversation, its chats
    /// and topics, as the owner's deletion does. Its conversation files stay.
    /// Refuses, changing nothing, a kept one, a live one not idle, a manager
    /// whose team still has members, and, for a manager, any other agent.
    /// `exited` is the owner's `delete_history` by key, for one whose worker
    /// may be another: it refuses only one a process runs. With `asked_ms_ago`
    /// one not proved unused since the owner asked is refused too.
    pub(super) fn delete_agent(
        &mut self,
        asked: &vendetta_protocol::rpc::teams::DeleteAgent,
    ) -> Result<vendetta_protocol::rpc::teams::AgentDeleted> {
        let (key, exited) = (asked.agent.as_str(), asked.exited);
        // Before anything that takes a while: it would seem asked later. An earlier time only keeps
        // more.
        let ago = asked.asked_ms_ago;
        let ago = ago.map(|ago| chrono::Utc::now().timestamp_millis() - ago.max(0));
        let asked_ms = ago.into_iter().chain(asked.unused_since_ms).min();
        let rejected = |reason: &str| vendetta_protocol::rpc::teams::AgentDeleted {
            agent: key.to_owned(),
            deleted: false,
            rejected: true,
            reason: Some(reason.to_owned()),
            ..Default::default()
        };
        let own = vendetta_protocol::on_its_worker(key);
        if vendetta_protocol::conversation_identity(own).is_some_and(|(of, _)| of == HARNESS) {
            return Ok(rejected("It is a group: delete it as one"));
        }
        let caller = match self.called_by()? {
            CalledBy::Owner => None,
            CalledBy::Agent(caller) => Some(caller),
            CalledBy::Unlisted(why) | CalledBy::Other(why) => {
                return Ok(rejected(&format!(
                    "owner_only: only the owner or an agent's manager deletes it: {why}"
                )));
            }
        };
        if exited {
            self.require_linked_owner("delete_agent of an exited conversation")?;
        }
        let teams = vendetta_agents::agents::teams::current();
        // Another worker's agent: that worker deletes it, as it deletes its
        // own, once this one checked a manager's rights on the shared teams.
        if let Some((worker, _)) = vendetta_protocol::worker_identity(key) {
            if let Some(caller) = &caller {
                if !teams.manages(caller, key) {
                    return Ok(rejected("A manager deletes only members of its own team"));
                }
                if teams.managers_of(key).len() > 1 {
                    return Ok(rejected(
                        "Another manager leads it too; release it from your team instead",
                    ));
                }
                if vendetta_agents::agents::bindings::is_declared(key, "") {
                    return Ok(rejected(vendetta_protocol::rpc::teams::DECLARED));
                }
            }
            // That worker hears the owner ask, whoever asked here, and alone knows what
            // is kept and declared there now: it is told whom it is for, and refuses.
            let answer = crate::worker::fleet::agent_call(
                key,
                "delete_agent",
                serde_json::to_value(vendetta_protocol::rpc::teams::DeleteAgent {
                    caller: None,
                    unless_kept: asked.unless_kept || !self.decides_for_owner(),
                    for_manager: asked.for_manager || caller.is_some(),
                    ..asked.clone()
                })?,
            );
            // Off, it may have the agent at work: only that worker can say, so all stays until
            // it is back. An agent's word is not kept that long.
            let answer = match answer {
                Err(error) if error.to_string().starts_with("worker_unreachable") => {
                    if caller.is_none() && !exited && !teams.members(key).is_empty() {
                        return Ok(rejected(LEADS));
                    }
                    let later = caller.is_none().then(|| {
                        crate::worker::fleet::delete_later(key, exited).inspect_err(|error| {
                            eprintln!("Fleet: a deletion for a worker that is off: {error:#}");
                        })
                    });
                    if let Some(Ok(deletion)) = later {
                        return Ok(vendetta_protocol::rpc::teams::AgentDeleted {
                            agent: key.to_owned(),
                            reason: Some(vendetta_protocol::rpc::deletions::DELETED_LATER.into()),
                            deletion: Some(deletion),
                            ..Default::default()
                        });
                    }
                    bail!(
                        "worker_unreachable: Its computer is off or can't be reached, so its chat \
                         stays; delete it once the computer is back"
                    )
                }
                answer => answer,
            };
            let mut deleted: vendetta_protocol::rpc::teams::AgentDeleted =
                serde_json::from_value(answer?)?;
            if deleted.deleted {
                crate::worker::fleet::deleted_elsewhere();
            }
            // Its conversation as this worker names it: one of that worker's, or of the one it
            // moved to.
            deleted.agent = match vendetta_protocol::worker_identity(&deleted.agent) {
                None => vendetta_protocol::worker_key(worker, &deleted.agent),
                Some((named, own)) => {
                    let asked = vendetta_protocol::worker_identity(key).map(|(_, asked)| asked);
                    (named == worker || asked == Some(own)).then(|| deleted.agent.clone())
                }
            }
            .context("The agent's worker did not say which conversation it deleted")?;
            // Its chats on this worker's own plugins are this worker's to
            // delete once that worker deleted it.
            if deleted.deleted {
                let topics =
                    match self.delete_orphaned_chats(&deleted.agent, Told::NotYet, false)? {
                        Some(topics) => topics,
                        // The coordinator may have had them deleted meanwhile.
                        None => {
                            vendetta_agents::agents::lifecycle::on_their_way(Some(&deleted.agent))?
                                .len()
                        }
                    };
                if topics > 0 {
                    deleted.topics = Some(deleted.topics.unwrap_or(0) + topics);
                }
            }
            return Ok(deleted);
        }
        // Asked before the listing: an agent missing from it would pass for an ended one.
        crate::control::server::ensure_listed()?;
        let live = self.call("list_agents", json!({}))?;
        let mut history = self.call("list_history", json!({"limit": 2000}))?;
        if conversation_of(key, &live["agents"]).is_none()
            && conversation_of(key, &history["entries"]).is_none()
        {
            // A listing holds the last week's: one quiet for longer is found by its key.
            history = self.call("list_history", json!({"conversation_key": key}))?;
        }
        // A conversation that never took a prompt is in no listing once it
        // ended, only in its team; one whose history entry is gone, only in
        // its chats; one its process left by `/clear` or `/resume`, by its key or nowhere.
        let conversation = conversation_of(key, &live["agents"])
            .or_else(|| conversation_of(key, &history["entries"]))
            .transpose()?;
        let conversation = match conversation {
            Some(conversation) => conversation,
            None if teams.is_manager(key)
                || !teams.managers_of(key).is_empty()
                || !vendetta_agents::agents::lifecycle::orphaned(key)?.is_empty()
                || history::is_recorded(key) =>
            {
                key.to_owned()
            }
            None => match vendetta_agents::agents::message_log::keeps(key) {
                Ok(true) => key.to_owned(),
                Ok(false) => {
                    // Another Delete may have taken all there was of it.
                    let _turn = Deleting::begin(key)?;
                    ensure!(deletion::gone(key)?, "unknown_agent: Unknown agent {key}");
                    // A copy of the message log may have it still, when this one was lost
                    // before the deletion was copied: it is noted and told again.
                    deletion::forgotten(key, Vec::new(), false)?;
                    return Ok(vendetta_protocol::rpc::teams::AgentDeleted {
                        agent: key.to_owned(),
                        deleted: true,
                        topics: Some(0),
                        ..Default::default()
                    });
                }
                Err(error) => return Err(error.context("Whether it has a chat here can't be told")),
            },
        };
        if let Some(caller) = &caller {
            if !teams.manages(caller, &conversation) {
                return Ok(rejected("A manager deletes only members of its own team"));
            }
            if teams.managers_of(&conversation).len() > 1 {
                return Ok(rejected(
                    "Another manager leads it too; release it from your team instead",
                ));
            }
        }
        let managed = caller.is_some() || asked.for_manager;
        if managed {
            if vendetta_agents::agents::bindings::is_declared(&conversation, "") {
                return Ok(rejected(vendetta_protocol::rpc::teams::DECLARED));
            }
        } else if !exited && self.master_conversation(&conversation)? {
            return Ok(rejected("The Master is never deleted; stop it instead"));
        }
        if !exited && !teams.members(&conversation).is_empty() {
            return Ok(rejected(if managed {
                "It manages a team that still has members; it deletes or releases them first"
            } else {
                LEADS
            }));
        }
        let kept = vendetta_agents::agents::kept::checked().map_err(anyhow::Error::msg)?;
        let mut processes = live["agents"]
            .as_array()
            .into_iter()
            .chain(history["entries"].as_array())
            .flatten()
            .filter(|entry| entry["conversation_key"] == conversation.as_str())
            .filter_map(|entry| entry["process_key"].as_str());
        let unless_kept = !exited || asked.unless_kept || !self.decides_for_owner();
        if unless_kept
            && (vendetta_agents::agents::kept::is_kept(&kept, &conversation, "")
                || processes.any(|process| kept.contains(process)))
        {
            return Ok(rejected(if managed {
                "The owner keeps this conversation"
            } else {
                KEPT
            }));
        }
        let running: Vec<Value> = live["agents"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|agent| agent["conversation_key"] == conversation.as_str())
            .cloned()
            .collect();
        if let Some(asked_ms) = asked_ms {
            match used_since(&conversation, &running, asked_ms) {
                Ok(None) => {}
                Ok(Some(why)) => return Ok(rejected(why)),
                // Why may name files, and stays here.
                Err(error) => {
                    eprintln!("Whether {conversation} was used can't be told: {error:#}");
                    return Ok(rejected(
                        "Vendetta could not tell whether it was used after that",
                    ));
                }
            }
        }
        if exited && !running.is_empty() {
            return Ok(rejected("It runs again"));
        }
        let (topics, continues) =
            match self.stop_and_delete(&conversation, &running, true, unless_kept)? {
                Ok(deleted) => deleted,
                Err(reason) => return Ok(rejected(reason)),
            };
        Ok(vendetta_protocol::rpc::teams::AgentDeleted {
            agent: conversation,
            deleted: true,
            topics: Some(topics),
            continues,
            ..Default::default()
        })
    }

    /// Stops a conversation's `running` agents, each with one SIGTERM once
    /// confirmed idle with no question open, waits for its confirmed exit,
    /// then deletes the exited conversation, its chats and topics, as the
    /// owner's deletion does. Its files stay. `settled`: an agent listed
    /// idle or Unknown with no question open, which the guarded stop
    /// refuses, is closed regardless. One that never took a prompt, which
    /// the history never records, leaves only Vendetta's own state, its
    /// teams and mutes among it, to forget; one whose history entry is gone
    /// leaves that and its chats. The number of chats and topics, and
    /// why what it was doing goes on; why, when it left the conversation alone:
    /// with `unless_kept`, one kept by the time it would go stays, stopped.
    pub(crate) fn stop_and_delete(
        &mut self,
        conversation: &str,
        running: &[Value],
        settled: bool,
        unless_kept: bool,
    ) -> Result<std::result::Result<(usize, Option<String>), &'static str>> {
        let _turn = Deleting::begin(conversation)?;
        // One whose terminal closed is listed no more while it still exits.
        let deadline = Instant::now() + vendetta_protocol::deadline("DELETE_EXIT", EXITING);
        while self.runs_unlisted(conversation)? {
            if Instant::now() >= deadline {
                return Ok(Err(UNLISTED));
            }
            std::thread::sleep(vendetta_protocol::scaled(Duration::from_millis(250)));
        }
        let mut continues = None;
        for agent in running {
            // Another Delete or a Stop may end it meanwhile, before this one's stop or during it.
            let ended = || {
                let process = agent["process_key"].as_str().and_then(process_identity);
                process.is_some_and(|(_, _, pid, start)| history::process_exited(pid, start))
            };
            if ended() {
                continue;
            }
            let state = agent["state"].as_str();
            let idle = matches!(state, Some("idle" | "input" | "limited"));
            let stuck = settled && (idle || state == Some("unknown"));
            if !(idle || stuck) || agent["question_pending"] == true {
                return Ok(Err(
                    "It is working, asking, or waiting on an approval; wait for it, or interrupt it first",
                ));
            }
            let id = agent["id"].as_str().context("Invalid agent listing")?;
            let mut closed = self.close_agent(id, true, Some(conversation))?;
            if !closed.terminated && stuck && !ended() {
                closed = self.close_agent(id, false, Some(conversation))?;
            }
            continues = continues.or(closed.continues.take());
            if ended() {
                continue;
            }
            if closed.stopping {
                return Ok(Err(
                    "It did not exit after Stop; force stop it, then delete it",
                ));
            }
            if !closed.terminated {
                return Ok(Err(
                    "It changed while being stopped and was left running; inspect it before trying again",
                ));
            }
        }
        match deletion::with_chats_of_now(|seen| {
            self.delete_stopped(conversation, running, unless_kept, seen)
        }) {
            Ok(topics) => Ok(Ok((topics, continues))),
            Err(error) if error.is::<vendetta_agents::agents::deletion::NowKept>() => {
                Ok(Err(if running.is_empty() {
                    KEPT
                } else {
                    KEPT_MEANWHILE
                }))
            }
            Err(error)
                if error.is::<vendetta_agents::agents::lifecycle::ChatsChanged>()
                    && !running.is_empty() =>
            {
                Ok(Err(vendetta_protocol::rpc::deletions::STOPPED_NOT_DELETED))
            }
            Err(error) => Err(error),
        }
    }

    /// Whether an agent of `conversation` runs now, listed or not: by a scan of this moment,
    /// the history, and what keepers noted, as of one just resumed that no scan has seen.
    pub(super) fn runs_now(&mut self, conversation: &str) -> Result<bool> {
        let (_, panes) = self.snapshot()?;
        let live = history::live_entries(&panes, &self.unplaced);
        let its = |entry: &history::Entry| {
            vendetta_agents::agents::lifecycle::conversation(entry) == conversation
        };
        Ok(live.iter().any(its)
            || !history::running(conversation).is_empty()
            || vendetta_agents::terminals::headless::may_run(conversation))
    }

    /// Whether a process last recorded with `conversation` runs, though no listing has it, as
    /// when its harness or terminal is not known now: it has not ended.
    fn runs_unlisted(&mut self, conversation: &str) -> Result<bool> {
        let (_, panes) = self.snapshot()?;
        let live = history::live_entries(&panes, &self.unplaced);
        let listed: HashSet<_> = live.iter().map(history::Entry::agent_key).collect();
        let running = history::running(conversation);
        Ok(running.iter().any(|one| !listed.contains(&one.agent_key())))
    }

    /// [`Self::stop_and_delete`] once `running` were stopped: the number of chats and topics.
    fn delete_stopped(
        &mut self,
        conversation: &str,
        running: &[Value],
        unless_kept: bool,
        seen: &[deletion::SeenChat],
    ) -> Result<usize> {
        // Its exit reaches the history with the next scan.
        let deadline = Instant::now() + Duration::from_secs(5);
        let entry = loop {
            let (entries, _, _) = self.auto_delete_view()?;
            let live = entries.iter().any(|entry| {
                !entry.exited
                    && vendetta_agents::agents::lifecycle::conversation(entry) == conversation
            });
            let exited = entries.into_iter().find(|entry| {
                entry.exited
                    && vendetta_agents::agents::lifecycle::conversation(entry) == conversation
            });
            let mut found = exited.filter(|_| !live);
            if found.is_none() && !live {
                // A listing reads only the newest journals: look in them all.
                // One that never took a prompt wrote no transcript, so none
                // keeps it once stopped: only its place in teams and the rest
                // of Vendetta's own state remain.
                let (_, panes) = self.snapshot()?;
                let mut recorded =
                    history::refresh_conversations(&panes, &self.unplaced, &[conversation]);
                let left = recorded.iter().position(history::went_on);
                let left = left.map(|at| recorded.swap_remove(at));
                if recorded.is_empty() {
                    // Its history entry is gone, aged out or deleted, but
                    // chats are still bound to it: they go as an exited
                    // conversation's do.
                    let chats =
                        self.orphaned_chats(conversation, Told::NotYet, unless_kept, seen)?;
                    if let Some(topics) = chats {
                        return Ok(topics);
                    }
                    if let Some(left) = left {
                        break history::apart(left);
                    }
                    let processes: Vec<String> = running
                        .iter()
                        .filter_map(|agent| agent["process_key"].as_str())
                        .map(str::to_owned)
                        .collect();
                    vendetta_agents::agents::deletion::forgotten(
                        conversation,
                        processes,
                        unless_kept,
                    )?;
                    return Ok(0);
                }
                if recorded.iter().all(|entry| entry.exited) {
                    found = recorded.into_iter().next();
                }
            }
            if let Some(entry) = found {
                break entry;
            }
            if Instant::now() >= deadline {
                bail!(
                    "It stopped, but its conversation was not seen exited in time; it was not deleted. Inspect it before trying again"
                )
            }
            std::thread::sleep(vendetta_protocol::scaled(Duration::from_millis(250)));
        };
        let plan = deletion::exited(&self.terminals.server_key()?, entry)?;
        deletion::has_seen(&plan, seen)?;
        let topics = plan.entries[0].1.len();
        deletion::carry_out(&plan, &self.terminals, self.caller(), unless_kept)?;
        Ok(topics)
    }

    /// Deletes the chats still bound to `conversation`, which no live agent
    /// or history entry here knows, as an exited conversation's: the number
    /// of chats and topics, or `None` when none are, or all are being deleted.
    pub(super) fn delete_orphaned_chats(
        &mut self,
        conversation: &str,
        told: Told,
        unless_kept: bool,
    ) -> Result<Option<usize>> {
        let _turn = Deleting::begin(conversation)?;
        deletion::with_chats_of_now(|seen| {
            self.orphaned_chats(conversation, told, unless_kept, seen)
        })
    }

    /// [`Self::delete_orphaned_chats`] in a turn already begun.
    fn orphaned_chats(
        &mut self,
        conversation: &str,
        told: Told,
        unless_kept: bool,
        seen: &[deletion::SeenChat],
    ) -> Result<Option<usize>> {
        // Read before what is bound: a deletion on its way may end in between, and
        // chats read as bound before that would be asked for though they are gone.
        let going = vendetta_agents::agents::lifecycle::on_their_way(None)?;
        let orphaned = vendetta_agents::agents::lifecycle::orphaned(conversation)?;
        if orphaned.is_empty() && seen.is_empty() {
            return Ok(None);
        }
        let mut plan = vendetta_agents::agents::deletion::planned(
            &self.terminals.server_key()?,
            Vec::new(),
            &[],
            orphaned,
        )?;
        deletion::has_seen(&plan, seen)?;
        // Deleted here already, as when its agent was deleted through this
        // worker: its plugin's router has them still to take.
        plan.entries
            .retain(|(_, bound)| bound.iter().any(|topic| !going.contains(topic)));
        if plan.entries.is_empty() {
            return Ok(None);
        }
        let topics = plan.entries.iter().map(|(_, bound)| bound.len()).sum();
        if told == Told::Already {
            vendetta_agents::agents::deletion::carry_out_told(
                &plan,
                &self.terminals,
                self.caller(),
                unless_kept,
            )?;
        } else {
            vendetta_agents::agents::deletion::carry_out(
                &plan,
                &self.terminals,
                self.caller(),
                unless_kept,
            )?;
        }
        Ok(Some(topics))
    }

    /// Takes back the owner's deletion of a conversation whose worker is off, or
    /// puts away one that worker refused. The owner's alone.
    pub(super) fn take_back_deletion(&self, key: &str) -> Result<Value> {
        self.require_owner_or_worker("take_back_deletion")?;
        Ok(serde_json::to_value(
            crate::worker::fleet::take_back_deletion(key)?,
        )?)
    }

    /// Keeps or stops keeping conversations named by conversation or process
    /// key, so auto-delete never deletes them. The owner's alone: the chooser,
    /// supervised plugins, and callers no agent runs. Refuses, changing
    /// nothing, a key to keep that no live agent or recorded conversation
    /// has; one to stop keeping may be any kept key. Keeping one ends its
    /// being ephemeral.
    pub(super) fn keep(&mut self, keys: &[String], kept: bool) -> Result<Value> {
        let conversations = self.mark_owned(
            &vendetta_agents::agents::kept::KEPT,
            &vendetta_agents::agents::kept::EPHEMERAL,
            keys,
            kept,
            "keeps conversations",
            false,
        )?;
        Ok(serde_json::to_value(vendetta_protocol::rpc::teams::Kept {
            agents: conversations,
            kept,
        })?)
    }

    /// Makes conversations ephemeral, so they go once idle, or no longer;
    /// as `keep`, and making one ephemeral stops keeping it. Refuses the Master.
    pub(super) fn ephemeral(&mut self, keys: &[String], ephemeral: bool) -> Result<Value> {
        let conversations = self.mark_owned(
            &vendetta_agents::agents::kept::EPHEMERAL,
            &vendetta_agents::agents::kept::KEPT,
            keys,
            ephemeral,
            "makes conversations ephemeral",
            true,
        )?;
        Ok(serde_json::to_value(
            vendetta_protocol::rpc::teams::Ephemeral {
                agents: conversations,
                ephemeral,
            },
        )?)
    }

    /// Puts conversations named by conversation or process key in the
    /// owner's `store`, taking them out of `other`, or takes them out of it;
    /// their conversation keys.
    pub(super) fn mark_owned(
        &mut self,
        store: &vendetta_agents::agents::kept::Store,
        other: &vendetta_agents::agents::kept::Store,
        keys: &[String],
        on: bool,
        what: &str,
        refuse_master: bool,
    ) -> Result<Vec<String>> {
        ensure!(!keys.is_empty(), "Name at least one agent");
        ensure!(
            keys.len() <= MAX_TEAM_CALL,
            "At most {MAX_TEAM_CALL} agents at once"
        );
        ensure!(
            self.launcher()?.is_none(),
            "Only the owner {what}; an agent may not"
        );
        if self.peer.is_some() {
            self.owner_check()
                .map_err(|why| anyhow::anyhow!("owner_only: only the owner {what}: {why}"))?;
        }
        let live = self.call("list_agents", json!({}))?;
        let history = self.call("list_history", json!({"limit": 2000}))?;
        let stored = store.current();
        let master = self.master_project();
        let mut conversations: Vec<String> = Vec::new();
        for key in keys {
            let conversation = match conversation_of(key, &live["agents"])
                .or_else(|| conversation_of(key, &history["entries"]))
                .transpose()?
            {
                Some(conversation) => conversation,
                None if !on && stored.contains(key) => key.clone(),
                None => bail!("Unknown agent {key}"),
            };
            if on && refuse_master {
                let is_master = live["agents"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .chain(history["entries"].as_array().into_iter().flatten())
                    .any(|entry| {
                        entry["conversation_key"] == conversation.as_str()
                            && vendetta_agents::agents::master_start::is_master(
                                master,
                                entry["project"].as_str().unwrap_or_default(),
                                entry["cwd"].as_str().unwrap_or_default(),
                            )
                    });
                ensure!(!is_master, "The Master is never ephemeral");
            }
            if !conversations.contains(&conversation) {
                conversations.push(conversation);
            }
        }
        // A process key set before its provider named the conversation is
        // the same conversation.
        let processes: Vec<String> = live["agents"]
            .as_array()
            .into_iter()
            .flatten()
            .chain(history["entries"].as_array().into_iter().flatten())
            .filter(|value| {
                value["conversation_key"]
                    .as_str()
                    .is_some_and(|key| conversations.iter().any(|named| named == key))
            })
            .filter_map(|value| value["process_key"].as_str().map(str::to_owned))
            .collect();
        store.update(|keys| {
            // Deleted while this waited for the marks' lock: no mark brings it back.
            if on {
                let named: Vec<&str> = conversations.iter().map(String::as_str).collect();
                if let Some(gone) = history::deleted_for_good(&named)
                    .unwrap_or_default()
                    .first()
                {
                    bail!("Unknown agent {gone}");
                }
            }
            vendetta_agents::agents::kept::set(keys, &conversations, on)?;
            if !on {
                vendetta_agents::agents::kept::set(keys, &processes, false)?;
            }
            Ok(())
        })?;
        if on {
            other.update(|keys| {
                vendetta_agents::agents::kept::set(keys, &conversations, false)?;
                vendetta_agents::agents::kept::set(keys, &processes, false)
            })?;
        }
        Ok(conversations)
    }

    /// The history as auto-delete judges it, the Master's project, and the
    /// host's server key.
    pub(crate) fn auto_delete_view(
        &mut self,
    ) -> Result<(Vec<history::Entry>, Option<&'static str>, String)> {
        crate::control::server::ensure_listed()?;
        let (server, panes) = self.snapshot()?;
        Ok((
            history::refresh(&panes, &self.unplaced, 2000),
            self.master_project(),
            server,
        ))
    }

    /// The history's current record of `listed`'s exact process and
    /// conversation, however long quiet, which must have exited.
    pub(super) fn exited_history(&mut self, listed: &history::Entry) -> Result<history::Entry> {
        crate::control::server::ensure_listed()?;
        let (_, panes) = self.snapshot()?;
        let key = vendetta_agents::agents::lifecycle::conversation(listed);
        let current = history::refresh_conversations(&panes, &self.unplaced, &[key.as_str()])
            .into_iter()
            .find(|current| {
                current.agent_key() == listed.agent_key() && current.session_id == listed.session_id
            })
            .context("This conversation is no longer in the history")?;
        ensure!(
            current.exited,
            "This agent is still running; stop it, or delete it from its chat"
        );
        ensure!(
            !history::went_on(&current),
            "Its agent went on to another conversation; delete it from its chat"
        );
        Ok(current)
    }
}
